//! Printed guitar tabs (a PDF or a picture) read into bars, and made into a Guitar Pro file and a song to play.
//!
//! `read` looks at the file; `make` does the whole job: reads it, finds a recording among the player's songs to line
//! it up with (or plays it on a synth guitar over a click), and saves the song.

mod bars;
mod glyphs;
mod gp;
mod img;
mod marks;
mod pdf;
mod read;
mod shapes;
mod song;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bars::{Bar, Frac, Hopo, frac};
use qrs_formats::Keys;

/// What `make` is asked for.
#[derive(Default)]
pub struct Options {
    /// The folder the song goes to, searched for a recording of it.
    pub songs: PathBuf,
    /// A .psarc or .feedpak of the same recording, chosen by hand.
    pub recording: Option<PathBuf>,
    /// Don't look for a recording: play over a click.
    pub click: bool,
    /// Where to save a Guitar Pro file (None: nowhere).
    pub gp: Option<PathBuf>,
    /// Replace files made before.
    pub replace: bool,
    pub tempo: Option<u32>,
    /// Notes, low string first: "D A D G B E".
    pub tuning: Option<String>,
}

/// A tab as read.
pub struct Tab {
    bars: Vec<Bar>,
    tuning: Vec<i32>,
    pub tempo: u32,
    pub title: String,
    pub artist: String,
    /// Said about the whole tab, and bar by bar (from 1).
    pub notes: Vec<String>,
    pub doubts: Vec<(usize, Vec<String>)>,
}

pub const STOPPED: &str = "Stopped";

fn stopped(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        Err(STOPPED.into())
    } else {
        Ok(())
    }
}

/// Don't-Dream_It's Over -> ' dont dream its over ', so spellings can be compared.
fn words(s: &str) -> String {
    let s = s
        .to_lowercase()
        .replace(['\'', '\u{2018}', '\u{2019}', '`'], "")
        .replace('&', " and ");
    let w: Vec<&str> = s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", w.join(" "))
}

/// The title and artist: from the heading Ultimate Guitar prints on a page, else the file's name.
fn names(lines: &[String], stem: &str) -> (String, String) {
    if let Some(l) = lines.first()
        && let Some((head, _)) = l.split_once(" @ Ultimate")
        && let Some((what, artist)) = head.rsplit_once(" by ")
        && (what.contains("CHORDS") || what.contains("TAB"))
    {
        let title = lines.get(1).map_or(stem, |t| t.as_str());
        return (title.to_string(), artist.trim().to_string());
    }
    match stem.split_once(" - ") {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => (t.trim().into(), a.trim().into()),
        _ => (stem.to_string(), String::new()),
    }
}

/// Note names low to high, 'E A D G B E' or 'Eb Ab Db Gb Bb Eb', as MIDI notes near standard tuning.
fn parse_tuning(s: &str, strings: usize) -> Option<Vec<i32>> {
    let mut pcs: Vec<i32> = Vec::new();
    let mut sign = false;
    for c in s.chars() {
        let step = match c {
            '#' | '\u{266f}' => 1,
            // (a small b after a note is a flat)
            'b' | '\u{266d}' => -1,
            _ => 0,
        };
        if step != 0 && sign {
            *pcs.last_mut()? += step;
            sign = false;
            continue;
        }
        sign = false;
        let at = "C D EF G A B".find(c.to_ascii_uppercase());
        if let Some(pc) = at.filter(|_| c.is_ascii_alphabetic()) {
            pcs.push(pc as i32);
            sign = true;
        }
    }
    let base = shapes::standard(strings);
    (pcs.len() == strings && base.len() == strings).then(|| {
        let near = |(pc, r): (&i32, &i32)| r + (pc - r + 6).rem_euclid(12) - 6;
        pcs.iter().zip(base).map(near).collect()
    })
}

/// Read a tab. Err: why it can't be, in words for the player.
pub fn read(file: &Path, o: &Options, stop: &AtomicBool) -> Result<Tab, String> {
    let (pages, lines) = pdf::open(file)?;
    let g = glyphs::glyphs();
    let mut strings = None;
    let mut notes: Vec<String> = Vec::new();
    let mut staves = Vec::new();
    for page in &pages {
        stopped(stop)?;
        let found = read::staves(page, strings);
        if found.is_empty() && page.w > 300 && page.h > 60 {
            notes.push(
                "One picture has no tab in it that could be found: check that no line is missing.".into(),
            );
        }
        for s in found {
            let n = *strings.get_or_insert(s.strings);
            if s.strings == n {
                staves.push(s);
            } else {
                notes.push(format!(
                    "Skipped a line of tab with {} strings: the others have {n}.",
                    s.strings
                ));
            }
        }
    }
    const NO_TAB: &str = "There is no guitar tab in this file that quickRS can read. It needs a tab with numbers on \
                          the strings, printed or saved from the computer, not text or a photo.";
    let strings = strings.ok_or(NO_TAB)?;
    // each line of the tab by itself, a few at a time
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    let hands = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    std::thread::scope(|s| {
        for _ in 0..hands.min(staves.len()) {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(staff) = staves.get(i) else { break };
                    let r = read::read_staff(g, staff);
                    done.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
                }
            });
        }
    });
    stopped(stop)?;
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|d| d.0);
    let mut tempo = o.tempo;
    let mut bars: Vec<Bar> = Vec::new();
    for (_, (read, t)) in done {
        tempo = tempo.or(t);
        for b in read {
            // several bars' rest is that many bars
            let more = Bar {
                warn: Vec::new(),
                ..b.clone()
            };
            let n = b.rest.max(1);
            bars.push(b);
            bars.extend(std::iter::repeat_n(more, n - 1));
        }
    }
    let read = bars
        .iter()
        .flat_map(|b| &b.beats)
        .filter(|c| !c.notes.is_empty())
        .count();
    if read < staves.len().max(4) {
        return Err(if lines.is_empty() && pages.len() == 1 {
            NO_TAB.into()
        } else {
            "This looks like words with chord names over them, not a tab: there are no numbers on strings to read. \
             Try the song's tab instead."
                .to_string()
        });
    }
    bars::link_ties(&mut bars);
    bars::fix_endings(&mut bars);
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let (title, artist) = names(&lines, &stem);
    let printed = lines.iter().find_map(|l| {
        let t = l.split_once("Tuning:")?.1.trim();
        parse_tuning(t.split("  ").next()?, strings)
    });
    let tuning = match &o.tuning {
        Some(t) => parse_tuning(t, strings).ok_or(format!("The tuning needs {strings} notes"))?,
        None => printed.unwrap_or_else(|| {
            notes.push("No tuning found on the page: standard tuning assumed.".into());
            shapes::standard(strings).to_vec()
        }),
    };
    let tempo = tempo.filter(|t| (20..=400).contains(t)).unwrap_or_else(|| {
        notes.push("No tempo found on the page: 120 used.".into());
        120
    });
    let doubts = check(&mut bars);
    shapes::label(&mut bars, &tuning);
    Ok(Tab {
        bars,
        tuning,
        tempo,
        title,
        artist,
        notes,
        doubts,
    })
}

/// Give every bar its time signature and its triplets, and list what doesn't add up.
fn check(bars: &mut [Bar]) -> Vec<(usize, Vec<String>)> {
    let mut time = (4, 4);
    let mut out = Vec::new();
    for (i, b) in bars.iter_mut().enumerate() {
        let mut w = b.warn.clone();
        b.time = time;
        if !b.beats.is_empty() {
            let want = b.length();
            if let [one] = &b.beats[..]
                && one.whole
            {
                b.beats.clear();
                continue;
            }
            marks::apply_groups(b, want);
            let total: Frac = b.beats.iter().map(|c| c.dur).sum();
            if total != want {
                let s = total * frac(time.1, 4);
                if b.sig && s.d == 1 {
                    time.0 = s.n;
                    b.time = time;
                    w.push(format!("time signature changes to {}/{}", time.0, time.1));
                } else {
                    w.push(format!("{ADDS_UP} {} beats, not {}", total.f(), want.f()));
                }
            }
            for (j, c) in b.beats.iter().enumerate() {
                w.extend(c.warn.iter().map(|t| format!("beat {}: {t}", j + 1)));
            }
            if b.extra > 12 {
                w.push("has a mark that was not read".into());
            }
        }
        if !w.is_empty() {
            out.push((i + 1, w));
        }
    }
    out
}

const ADDS_UP: &str = "rhythm adds up to";

impl Tab {
    /// MIDI notes, low string first.
    pub fn tuning(&self) -> &[i32] {
        &self.tuning
    }

    pub fn strings(&self) -> usize {
        self.tuning.len()
    }

    pub fn bars(&self) -> usize {
        self.bars.len()
    }

    /// Bars whose rhythm came out wrong.
    pub fn broken(&self) -> usize {
        let bad = |w: &&(usize, Vec<String>)| w.1.iter().any(|t| t.contains(ADDS_UP));
        self.doubts.iter().filter(bad).count()
    }

    /// How long it takes to play, repeats included, in seconds.
    pub fn seconds(&self) -> f64 {
        let beats: Frac = bars::play_order(&self.bars)
            .iter()
            .map(|i| self.bars[*i].length())
            .sum();
        beats.f() * 60.0 / self.tempo as f64
    }

    /// Every bar as it was read, a line each.
    pub fn dump(&self) -> String {
        let mut s = String::new();
        for (i, b) in self.bars.iter().enumerate() {
            let _ = write!(s, "{} {}/{} ", i + 1, b.time.0, b.time.1);
            if b.beats.is_empty() {
                s.push_str("rest\n");
                continue;
            }
            if b.start {
                s.push_str("|: ");
            }
            if let Some(a) = b.alt.as_ref().filter(|a| !a.is_empty()) {
                let _ = write!(s, "[{a:?}] ");
            }
            if let Some(n) = b.end {
                let _ = write!(s, "(x{n}) ");
            }
            let beats: Vec<String> = b.beats.iter().map(dump_beat).collect();
            s.push_str(&beats.join(" | "));
            s.push('\n');
        }
        s
    }

    /// What was read, in a few lines; false: something to look at.
    fn report(&self, say: &dyn Fn(String, bool)) {
        let by = if self.artist.is_empty() {
            String::new()
        } else {
            format!(" by {}", self.artist)
        };
        let secs = self.seconds() as u64;
        say(
            format!(
                "{}{by}: {} bars, tempo {}, {} strings, about {}:{:02} long",
                self.title,
                self.bars.len(),
                self.tempo,
                self.strings(),
                secs / 60,
                secs % 60
            ),
            true,
        );
        for n in &self.notes {
            say(n.clone(), false);
        }
        if self.doubts.is_empty() {
            say("Nothing looked doubtful.".into(), true);
            return;
        }
        say("Check these bars:".into(), false);
        for (i, w) in &self.doubts {
            say(format!("  bar {i}: {}", w.join("; ")), false);
        }
    }
}

fn dump_beat(c: &bars::Beat) -> String {
    let mut s = String::from(match (c.rest, c.tie, c.ghost) {
        (true, ..) => "r",
        (_, true, _) => "t",
        (_, _, true) => "g",
        _ => "",
    });
    if c.stacc {
        s.push('.');
    }
    let mut n: Vec<_> = c.notes.iter().collect();
    n.sort_by_key(|t| std::cmp::Reverse(t.line));
    let fret = |t: &bars::Note| t.fret.map_or("x".to_string(), |f| f.to_string());
    let all: Vec<String> = n.iter().map(|t| format!("{}:{}", t.line + 1, fret(t))).collect();
    s += &all.join(",");
    let _ = write!(s, "={}", c.dur.n);
    if c.dur.d != 1 {
        let _ = write!(s, "/{}", c.dur.d);
    }
    for t in &c.notes {
        let x = &t.signs;
        let mut k: Vec<String> = Vec::new();
        let slur = |h: Option<Hopo>| h.map(gp::hopo);
        if let Some(h) = slur(x.hopo) {
            k.push(format!("hopo:{h}"));
        }
        if let Some(h) = slur(x.from) {
            k.push(format!("from:{h}"));
        }
        if let Some(v) = x.slide {
            k.push(format!("slide:{v:?}").to_lowercase());
        }
        if let Some(up) = x.out {
            k.push(format!("out:{}", if up { "up" } else { "down" }));
        }
        if let Some(below) = x.into {
            k.push(format!("in:{}", if below { "below" } else { "above" }));
        }
        if let Some(b) = x.bend {
            let (p, r) = (
                if b.pre { " pre" } else { "" },
                if b.release { " release" } else { "" },
            );
            k.push(format!("bend:{}{p}{r}", b.to));
        }
        if !k.is_empty() {
            let _ = write!(s, " <{} {}>", t.line + 1, k.join(" "));
        }
    }
    s
}

/// Read a tab and make its song. `say` hears what's read and done, a line at a time (false: something to look at).
/// The song's file, which may be one made before; Err: why there's none.
pub fn make(
    file: &Path,
    o: &Options,
    keys: &Keys,
    stop: &AtomicBool,
    say: &dyn Fn(String, bool),
) -> Result<PathBuf, String> {
    let tab = read(file, o, stop)?;
    tab.report(say);
    if let Some(out) = &o.gp {
        if out.exists() && !o.replace {
            say(
                format!("{} is already there, so it was left alone.", song::name_of(out)),
                true,
            );
        } else {
            let score = gp::Score {
                bars: &tab.bars,
                tuning: &tab.tuning,
                tempo: tab.tempo,
                title: &tab.title,
                artist: &tab.artist,
            };
            // (a tab in a folder that can't be written to still makes a song)
            match gp::write(out, &score) {
                Ok(()) => say(format!("Guitar Pro file: {}", song::name_of(out)), true),
                Err(e) => say(e, false),
            }
        }
    }
    let broken = tab.broken();
    if broken as f64 > 0.15 * tab.bars.len() as f64 {
        return Err(format!(
            "{broken} of {} bars have the wrong rhythm: this tab uses signs quickRS can't read yet, so a song made \
             from it would be out of time.",
            tab.bars.len()
        ));
    }
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    song::make(&tab, &stem, o, keys, stop, say)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunings_are_read_near_standard() {
        assert_eq!(parse_tuning("E A D G B E", 6).unwrap(), [40, 45, 50, 55, 59, 64]);
        assert_eq!(
            parse_tuning("E\u{266d} A\u{266d} D\u{266d} G\u{266d} B\u{266d} E\u{266d}", 6).unwrap(),
            [39, 44, 49, 54, 58, 63]
        );
        assert_eq!(parse_tuning("DADGBE", 6).unwrap(), [38, 45, 50, 55, 59, 64]);
        assert_eq!(
            parse_tuning("F# B E A C# F#", 6).unwrap(),
            [42, 47, 52, 57, 61, 66]
        );
        assert!(parse_tuning("E A D G", 6).is_none());
    }

    #[test]
    fn names_come_from_the_page_or_the_file() {
        let l = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let page = l(&[
            "23/12/2026, 20:50  (1) OFFICIAL A SONG CHORDS & TABS by Some One @ Ultimate-Guitar.Com",
            "A Song",
            "Some One",
        ]);
        assert_eq!(names(&page, "x"), ("A Song".into(), "Some One".into()));
        assert_eq!(
            names(&[], "Some One - A Song"),
            ("A Song".into(), "Some One".into())
        );
        assert_eq!(names(&l(&["Hello"]), "tab"), ("tab".into(), String::new()));
        assert_eq!(words("Don't-Dream_It\u{2019}s Over"), " dont dream its over ");
    }
}
