//! The bars as a song to play: a .feedpak lined up with a recording the player has, or on a synth guitar over a click.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};

use qrs_formats::feedpak::FeedpakPackage;
use qrs_formats::{Keys, Package, feedpak::is_feedpak};
use qrs_library::feedpak_export::{self, r3};
use serde_json::{Map, Value, json};

use crate::bars::{Bar, Hopo, Note, Slide, frac, play_order, whole};
use crate::shapes::standard;
use crate::{Options, Tab, stopped, words};

type Files = BTreeMap<String, Vec<u8>>;
/// The most a recording's files may take together.
const MOST: u64 = 1 << 30;
const RATE: u32 = 48000;

pub fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Songs made here end in these, so they're never taken for a recording.
fn made_here(stem: &str) -> bool {
    [
        "(guitar tab)",
        "(guitar tab, click)",
        "(bass tab)",
        "(bass tab, click)",
    ]
    .iter()
    .any(|e| stem.ends_with(e))
}

fn songs_in(folder: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let p = f.path();
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
        if matches!(ext.as_deref(), Some("psarc" | "feedpak")) {
            out.push(p);
        } else if depth > 0 && p.is_dir() {
            songs_in(&p, depth - 1, out);
        }
    }
}

/// The player's songs with the tab's title (and artist, when known), best first.
fn find_songs(folder: &Path, stem: &str, title: &str, artist: &str) -> Vec<PathBuf> {
    let mut want = vec![(words(title), words(artist))];
    if let Some((a, t)) = stem.split_once(" - ") {
        want.push((words(t), words(a)));
    }
    for (_, a) in &mut want {
        // 'The Beatles' also finds 'Beatles'
        if let Some(rest) = a.strip_prefix(" the ").filter(|r| !r.is_empty()) {
            *a = format!(" {rest}");
        }
    }
    let mut all = Vec::new();
    songs_in(folder, 6, &mut all);
    let mut found: Vec<(bool, usize, PathBuf)> = all
        .into_iter()
        .filter_map(|f| {
            let s = f.file_stem()?.to_string_lossy().into_owned();
            let w = words(&s);
            let fits = w == words(stem)
                || want.iter().any(|(t, a)| {
                    !t.trim().is_empty() && w.contains(t) && (a.trim().is_empty() || w.contains(a))
                });
            (fits && !made_here(&s)).then(|| (!s.ends_with("_p"), s.chars().count(), f))
        })
        .collect();
    found.sort();
    found.into_iter().map(|f| f.2).collect()
}

/// Every file of a pack, by its path in it.
fn files_of(path: &Path) -> Result<Files, String> {
    let bad = |e: &dyn std::fmt::Display| format!("{} can't be read: {e}", name_of(path));
    let mut out = Files::new();
    let mut room = MOST;
    if path.is_dir() {
        let mut look = vec![path.to_path_buf()];
        while let Some(d) = look.pop() {
            for f in std::fs::read_dir(&d).map_err(|e| bad(&e))? {
                let f = f.map_err(|e| bad(&e))?;
                let kind = f.file_type().map_err(|e| bad(&e))?;
                if kind.is_dir() {
                    look.push(f.path());
                } else if kind.is_file() {
                    room = room
                        .checked_sub(f.metadata().map_or(0, |m| m.len()))
                        .ok_or_else(|| bad(&"it's too big"))?;
                    let rel = f.path();
                    let rel = rel.strip_prefix(path).map_err(|e| bad(&e))?;
                    let name: Vec<String> = rel.iter().map(|c| c.to_string_lossy().into_owned()).collect();
                    out.insert(name.join("/"), std::fs::read(f.path()).map_err(|e| bad(&e))?);
                }
            }
        }
        return Ok(out);
    }
    let f = std::fs::File::open(path).map_err(|e| bad(&e))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| bad(&e))?;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| bad(&e))?;
        if !f.is_file() {
            continue;
        }
        let Some(name) = f.enclosed_name() else { continue };
        let name: Vec<String> = name.iter().map(|c| c.to_string_lossy().into_owned()).collect();
        let mut data = Vec::new();
        f.by_ref()
            .take(room + 1)
            .read_to_end(&mut data)
            .map_err(|e| bad(&e))?;
        room = room
            .checked_sub(data.len() as u64)
            .ok_or_else(|| bad(&"it's too big"))?;
        out.insert(name.join("/"), data);
    }
    // a pack zipped with its folder
    if !out.contains_key("manifest.yaml")
        && let Some(top) = out
            .keys()
            .find_map(|k| k.strip_suffix("manifest.yaml").map(str::to_string))
    {
        out = out
            .into_iter()
            .filter_map(|(k, v)| Some((k.strip_prefix(&top)?.to_string(), v)))
            .collect();
    }
    Ok(out)
}

/// An existing song's files and manifest.
fn open_song(path: &Path, keys: &Keys) -> Result<(Files, Map<String, Value>), String> {
    let bad = |e: &dyn std::fmt::Display| format!("{} can't be read: {e}", name_of(path));
    if is_feedpak(path) {
        let man = FeedpakPackage::open(path).map_err(|e| bad(&e))?.manifest;
        return Ok((files_of(path)?, man));
    }
    let mut p = Package::open(path, keys, None).map_err(|e| bad(&e))?;
    if p.song_keys().len() > 1 {
        return Err(format!(
            "{} holds several songs, so it can't be used",
            name_of(path)
        ));
    }
    let by = format!("quickRS {}", env!("CARGO_PKG_VERSION"));
    let r = feedpak_export::build(&mut p, &name_of(path), false, &by).map_err(|e| bad(&e))?;
    let man = r
        .files
        .get("manifest.yaml")
        .and_then(|m| serde_norway::from_slice(m).ok())
        .ok_or_else(|| bad(&"it has no manifest"))?;
    Ok((r.files, man))
}

fn part(files: &Files, name: Option<&Value>) -> Option<Value> {
    let mut text = files.get(name?.as_str()?)?.as_slice();
    text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    serde_json::from_slice(text).ok()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], |a| a)
}

/// A song's beat times, and which of them start a bar.
fn grid(files: &Files, man: &Map<String, Value>) -> Result<(Vec<f64>, Vec<usize>), String> {
    let t = part(files, man.get("song_timeline")).unwrap_or_default();
    let beats = list(&t, "beats");
    let times: Vec<f64> = beats.iter().filter_map(|b| b["time"].as_f64()).collect();
    let downs: Vec<usize> = (0..beats.len())
        .filter(|i| beats[*i]["measure"].as_f64().is_some_and(|m| m > 0.0))
        .collect();
    if times.len() < 2 || times.len() != beats.len() || downs.is_empty() {
        return Err("that song has no beats to line the tab up with".into());
    }
    Ok((times, downs))
}

/// (time, pitch class) of every note in the song's own parts.
fn pitches(files: &Files, man: &Map<String, Value>) -> Vec<(f64, i32)> {
    let mut out = Vec::new();
    let yes = |n: &Value, k: &str| n.get(k).and_then(Value::as_bool).unwrap_or(false);
    let int = |v: &Value| v.as_f64().unwrap_or(0.0) as i32;
    for a in man
        .get("arrangements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut tn: Vec<i32> = list(a, "tuning").iter().map(int).collect();
        if tn.is_empty() {
            tn = vec![0; 6];
        }
        let base: &[i32] = if a["type"] == "bass" && tn.len() == 6 {
            &[28, 33, 38, 43, 47, 52]
        } else {
            standard(tn.len())
        };
        let capo = a.get("capo").map_or(0, int);
        let Some(c) = part(files, a.get("file")) else {
            continue;
        };
        let alone = list(&c, "notes").iter().map(|n| (n, &n["t"]));
        let chords = list(&c, "chords")
            .iter()
            .flat_map(|h| list(h, "notes").iter().map(move |n| (n, &h["t"])));
        for (n, t) in alone.chain(chords) {
            let s = n["s"].as_u64().unwrap_or(99) as usize;
            if let (Some(tune), Some(open), Some(t)) = (tn.get(s), base.get(s), t.as_f64())
                && !yes(n, "mt")
                && !yes(n, "fhm")
            {
                out.push((t, (open + tune + int(&n["f"]) + capo).rem_euclid(12)));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// Where tab bar 1 belongs in the song: its bar (from 0), how well it fits, and how far ahead of the next best. By
/// chords that fit the notes and bars of the same length.
fn find_start(
    bars: &[Bar],
    tuning: &[i32],
    times: &[f64],
    downs: &[usize],
    pitches: &[(f64, i32)],
) -> Option<(i64, f64, f64)> {
    let low: Vec<BTreeSet<i32>> = bars
        .iter()
        .map(|b| {
            let lowest = |c: &crate::bars::Beat| {
                let p = |n: &Note| Some(tuning[tuning.len() - 1 - n.line] + n.fret?);
                c.notes.iter().filter_map(p).min()
            };
            b.beats
                .iter()
                .filter_map(lowest)
                .map(|p| p.rem_euclid(12))
                .collect()
        })
        .collect();
    let count = downs.len();
    let inside: Vec<BTreeSet<i32>> = (0..count)
        .map(|j| {
            let to = downs.get(j + 1).map_or(1e9, |e| times[*e]);
            let on = times[downs[j]] - 0.04..to - 0.04;
            pitches
                .iter()
                .filter(|p| on.contains(&p.0))
                .map(|p| p.1)
                .collect()
        })
        .collect();
    let mut res: Vec<(f64, i64)> = Vec::new();
    for s in -2..count as i64 {
        let (mut fit, mut total, mut bad) = (0.0, 0, 0);
        for (i, b) in bars.iter().enumerate() {
            let Some(j) = usize::try_from(i as i64 + s).ok().filter(|j| *j < count) else {
                bad += 1;
                continue;
            };
            if j + 1 < count && (downs[j + 1] - downs[j]) as i64 != b.time.0 {
                bad += 1;
            }
            if !low[i].is_empty() && !inside[j].is_empty() {
                total += 1;
                fit += low[i].intersection(&inside[j]).count() as f64 / low[i].len() as f64;
            }
        }
        if total as f64 >= (bars.len() as f64 / 2.0).min(8.0) && total > 0 {
            res.push((fit / total as f64 - bad as f64 / bars.len() as f64, s));
        }
    }
    res.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let best = res.first()?;
    Some((best.1, best.0, best.0 - res.get(1).map_or(0.0, |r| r.0)))
}

fn pad(v: &[i32]) -> Vec<i32> {
    let mut v = v.to_vec();
    v.resize(v.len().max(6), -1);
    v
}

/// Hammer-ons, slides and bends the way quickRS's charts name them. `next`: the string's fret in the next beat.
fn signs(n: &mut Map<String, Value>, note: &Note, fret: i32, sus: f64, next: Option<i32>) {
    let x = &note.signs;
    if let Some(h) = x.from {
        let k = if h == Hopo::Hammer { "ho" } else { "po" };
        n.insert(k.into(), true.into());
    }
    if let (Some(s), Some(to)) = (x.slide, next) {
        n.insert("sl".into(), to.into());
        if s == Slide::Legato {
            n.insert("ln".into(), true.into());
        }
    } else if let Some(up) = x.out {
        let to = if up { (fret + 5).min(24) } else { (fret - 5).max(0) };
        n.insert("slu".into(), to.into());
    }
    if let Some(b) = x.bend {
        let v = b.to;
        let mut c = vec![(0.0, if b.pre { v } else { 0.0 })];
        if !b.pre {
            c.push((sus * if b.release { 0.25 } else { 0.5 }, v));
        }
        if b.release {
            c.extend([(sus * 0.5, v), (sus, 0.0)]);
        } else {
            c.push((sus, v));
        }
        n.insert("bn".into(), v.into());
        let c: Vec<Value> = c.iter().map(|(t, v)| json!({"t": r3(*t), "v": v})).collect();
        n.insert("bnv".into(), c.into());
    }
}

struct Struck {
    t: f64,
    chord: Option<usize>,
    notes: Vec<Map<String, Value>>,
}

struct Chart {
    json: Value,
    offsets: Vec<i32>,
    notes: usize,
    chords: usize,
}

/// The part: every beat of the tab placed on the song's beats. `start`: the beat where bar 1 begins.
fn chart(bars: &[&Bar], tuning: &[i32], times: &[f64], start: i64, name: &str) -> Chart {
    let ns = tuning.len();
    let at = |x: f64| {
        let i = (x.max(0.0) as usize).min(times.len() - 2);
        r3(times[i] + (x - i as f64) * (times[i + 1] - times[i]))
    };
    let mut struck: Vec<Struck> = Vec::new();
    let mut templates: Vec<Value> = Vec::new();
    let mut ids: HashMap<(bool, String, Vec<i32>, Vec<i32>), usize> = HashMap::new();
    let (mut anchors, mut hands): (Vec<(f64, i32, i32)>, Vec<(usize, f64, f64)>) = (Vec::new(), Vec::new());
    let mut ringing: HashMap<usize, (usize, usize)> = HashMap::new(); // string -> which of `struck`, which note
    let mut held: HashMap<usize, i32> = HashMap::new();
    let mut pos = whole(start);
    for (bi, b) in bars.iter().enumerate() {
        let mut p = pos;
        for (ci, c) in b.beats.iter().enumerate() {
            let after = bars.get(bi + 1).map_or(&[][..], |b| &b.beats);
            let next = b.beats[ci + 1..]
                .iter()
                .chain(after)
                .find(|x| !x.notes.is_empty());
            let next = |st: usize| next?.notes.iter().rev().find(|m| ns - 1 - m.line == st)?.fret;
            let t = at(p.f());
            let step = c.dur * frac(b.time.1, 4);
            let end = at((p + step).f());
            if c.tie {
                // it rings on: lengthen the notes that started it
                for m in &c.notes {
                    if let Some(&(i, k)) = ringing.get(&(ns - 1 - m.line)) {
                        let sus = r3((end - struck[i].t) * 0.95);
                        struck[i].notes[k].insert("sus".into(), sus.into());
                    }
                }
            } else if t >= 0.0 && !c.notes.is_empty() {
                let mut own: Vec<Map<String, Value>> = Vec::new();
                let mut frets: Vec<(usize, i32, bool)> = Vec::new(); // string, fret, muted
                let mut sorted: Vec<&Note> = c.notes.iter().collect();
                sorted.sort_by_key(|n| std::cmp::Reverse(n.line));
                for m in sorted {
                    let st = ns - 1 - m.line;
                    let f = m.fret.unwrap_or_else(|| held.get(&st).copied().unwrap_or(0));
                    let mut n = Map::new();
                    n.insert("s".into(), st.into());
                    n.insert("f".into(), f.into());
                    let x = &m.signs;
                    let mut sus = 0.0;
                    if m.fret.is_none() {
                        n.insert("mt".into(), true.into());
                        n.insert("fhm".into(), true.into());
                    } else if c.dur > frac(1, 2) || x.slide.is_some() || x.out.is_some() || x.bend.is_some() {
                        sus = r3((end - t) * 0.9);
                        n.insert("sus".into(), sus.into());
                    }
                    if m.fret.is_some() {
                        signs(&mut n, m, f, sus, next(st));
                    }
                    ringing.insert(st, (struck.len(), own.len()));
                    frets.push((st, f, m.fret.is_none()));
                    own.push(n);
                }
                let new: HashMap<usize, i32> = frets.iter().filter(|f| !f.2).map(|f| (f.0, f.1)).collect();
                if !new.is_empty()
                    && (new.len() >= held.len() || new.iter().any(|(k, v)| held.get(k) != Some(v)))
                {
                    held = new;
                }
                let mut chord = None;
                if own.len() == 1 {
                    own[0].insert("t".into(), t.into());
                } else {
                    let mut fr = vec![-1; ns.max(6)];
                    // (the lowest of two on one string, as they're sorted)
                    for (s, f, _) in frets.iter().rev() {
                        fr[*s] = *f;
                    }
                    let (name, fingers) = c.shape.as_ref().map_or((String::new(), Vec::new()), |h| {
                        (h.name.clone(), h.fingers.clone())
                    });
                    let fi: Vec<i32> = fr
                        .iter()
                        .zip(pad(&fingers))
                        .map(|(f, g)| if *f > 0 { g } else { -1 })
                        .collect();
                    let id = *ids
                        .entry((false, name.clone(), fr.clone(), fingers))
                        .or_insert(templates.len());
                    if id == templates.len() {
                        templates.push(json!({"name": name, "frets": fr, "fingers": fi}));
                    }
                    chord = Some(id);
                }
                let on = || frets.iter().map(|f| f.1).filter(|f| *f > 0);
                if let (Some(lo), Some(hi)) = (on().min(), on().max()) {
                    let reached = |a: &(f64, i32, i32)| a.1 <= lo && hi < a.1 + a.2;
                    if !anchors.last().is_some_and(reached) {
                        anchors.push((t, lo, (hi - lo + 1).max(4)));
                    }
                }
                struck.push(Struck { t, chord, notes: own });
            }
            if let Some(h) = c.shape.as_ref().filter(|_| p + step > whole(0)) {
                let id = *ids
                    .entry((true, h.name.clone(), h.frets.clone(), Vec::new()))
                    .or_insert(templates.len());
                if id == templates.len() {
                    let (fr, fi) = (pad(&h.frets), pad(&h.fingers));
                    templates.push(json!({"name": h.name, "frets": fr, "fingers": fi}));
                }
                if h.start || hands.last().is_none_or(|l| l.0 != id) {
                    hands.push((id, t.max(0.0), end));
                }
                if let Some(l) = hands.last_mut() {
                    l.2 = end;
                }
            }
            p = p + step;
        }
        pos = pos + whole(b.time.0);
    }
    let (mut notes, mut chords) = (Vec::new(), Vec::new());
    for s in struck {
        match s.chord {
            Some(id) => chords.push(json!({"t": s.t, "id": id, "notes": s.notes})),
            None => notes.extend(s.notes.into_iter().map(Value::Object)),
        }
    }
    let offsets: Vec<i32> = tuning.iter().zip(standard(ns)).map(|(a, b)| a - b).collect();
    let anchors: Vec<Value> = anchors
        .iter()
        .map(|a| json!({"time": a.0, "fret": a.1, "width": a.2}))
        .collect();
    let hands: Vec<Value> = hands
        .iter()
        .map(|h| json!({"chord_id": h.0, "start_time": h.1, "end_time": h.2}))
        .collect();
    Chart {
        notes: notes.len(),
        chords: chords.len(),
        json: json!({
            "name": name, "tuning": offsets, "capo": 0, "notes": notes, "chords": chords,
            "anchors": anchors, "handshapes": hands, "templates": templates,
        }),
        offsets,
    }
}

/// How long one beat of a bar lasts, in seconds.
fn beat_of(b: &Bar, tempo: u32) -> f64 {
    60.0 / tempo as f64 * 4.0 / b.time.1 as f64
}

/// A metronome for the whole tab after a one-bar count-in, with a high click on beat 1; and where bar 1 begins.
fn click(bars: &[&Bar], tempo: u32) -> (Vec<f32>, f64) {
    let rate = RATE as f64;
    let tick = |f: f64, g: f64| -> Vec<f32> {
        (0..(rate * 0.05) as usize)
            .map(|i| i as f64 / rate)
            .map(|t| (g * (std::f64::consts::TAU * f * t).sin() * (-t * 90.0).exp()) as f32)
            .collect()
    };
    let (high, low) = (tick(1600.0, 0.8), tick(1000.0, 0.5));
    let (mut at, mut hits) = (0.5, Vec::new());
    for b in bars.iter().take(1).chain(bars) {
        for q in 0..b.time.0 {
            hits.push((at, q == 0));
            at += beat_of(b, tempo);
        }
    }
    let mut out = vec![0.0; ((at + 1.5) * rate) as usize];
    for (t, first) in hits {
        let i = (t * rate).round() as usize;
        for (o, v) in out[i..].iter_mut().zip(if first { &high } else { &low }) {
            *o += v;
        }
    }
    let start = bars.first().map_or(0.0, |b| b.time.0 as f64 * beat_of(b, tempo));
    (out, 0.5 + start)
}

fn ogg(pcm: &[f32]) -> Result<Vec<u8>, String> {
    use std::num::{NonZeroU8, NonZeroU32};
    let bad = |e: vorbis_rs::VorbisError| format!("The sound can't be saved: {e}");
    let rate = NonZeroU32::new(RATE).unwrap_or(NonZeroU32::MIN);
    let mut e = vorbis_rs::VorbisEncoderBuilder::new_with_serial(rate, NonZeroU8::MIN, Vec::new(), 1)
        .bitrate_management_strategy(vorbis_rs::VorbisBitrateManagementStrategy::QualityVbr {
            target_quality: 0.6,
        })
        .build()
        .map_err(bad)?;
    for c in pcm.chunks(4096) {
        e.encode_audio_block([c]).map_err(bad)?;
    }
    e.finish().map_err(bad)
}

/// Mix quickRS's synth guitar playing the part into the click. `pack`: a song with the part in it, just saved.
fn add_guitar(pack: &Path, id: &str, pcm: &mut [f32], bass: bool, stop: &AtomicBool) -> Result<(), String> {
    use qrs_audio::synth;
    use qrs_audio::tone::Preset;
    let mut p = FeedpakPackage::open(pack).map_err(|e| e.to_string())?;
    let file = format!("arrangements/{id}.json");
    let info = p
        .arrangements
        .iter()
        .find(|a| a.chart.feedpak_file() == Some(&file))
        .cloned()
        .ok_or("the part is missing")?;
    let arr = p.load(&info, 1.0).map_err(|e| e.to_string())?;
    let tone = if bass { Preset::Bass } else { Preset::Clean };
    let g = synth::render_part(
        &synth::notes_of(&arr),
        &arr.open_string_midi(),
        bass,
        Some(tone.params()),
        RATE,
        pcm.len(),
        0.0,
        stop,
        &AtomicU32::new(0),
    )
    .ok_or(crate::STOPPED)?;
    let top = |v: &[f32]| v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let gain = GUITAR / top(&g).max(1e-6);
    for (o, v) in pcm.iter_mut().zip(&g) {
        *o = *o * 0.35 + v * gain;
    }
    let loud = (0.97 / top(pcm).max(1e-6)).min(1.0);
    pcm.iter_mut().for_each(|v| *v *= loud);
    Ok(())
}
/// The guitar's loudest moment over the click.
const GUITAR: f32 = 0.7;

/// What the tab goes onto: the rest of a song, and where its beats are.
struct Under {
    files: Files,
    man: Map<String, Value>,
    title: String,
    times: Vec<f64>,
    /// The beat where the tab begins.
    start: i64,
    /// The click, for a song made from nothing.
    pcm: Option<Vec<f32>>,
}

fn on_recording(
    song: &Path,
    bars: &[&Bar],
    tab: &Tab,
    kind: &str,
    keys: &Keys,
    say: &dyn Fn(String, bool),
) -> Result<Under, String> {
    let (mut files, mut man) = open_song(song, keys)?;
    let (mut times, downs) = grid(&files, &man)?;
    let own: Vec<Bar> = bars.iter().map(|b| (*b).clone()).collect();
    let (s, score, _) = find_start(&own, &tab.tuning, &times, &downs, &pitches(&files, &man))
        .filter(|f| f.1 >= 0.6 && f.2 >= 0.05)
        .ok_or("the tab doesn't clearly fit that recording")?;
    let start = match usize::try_from(s) {
        Ok(s) => downs[s] as i64,
        Err(_) => downs[0] as i64 - bars.iter().take(-s as usize).map(|b| b.time.0).sum::<i64>(),
    };
    let at = times
        .get(usize::try_from(start).unwrap_or(0))
        .copied()
        .unwrap_or(0.0);
    say(
        format!(
            "Lined up with {}: tab bar 1 is song bar {} at {at:.2} s ({:.0}% match)",
            name_of(song),
            s + 1,
            score * 100.0
        ),
        true,
    );
    let total: i64 = bars.iter().map(|b| b.time.0).sum();
    while (times.len() as i64) < start + total + 2 {
        let n = times.len();
        times.push(times[n - 1] + times[n - 1] - times[n - 2]);
    }
    // (the same title and length would be hidden behind the original)
    let own = man.get("title").and_then(Value::as_str).unwrap_or(&tab.title);
    let title = format!("{own} ({kind} tab)");
    man.remove("rocksmith");
    if let Some(a) = man.get_mut("arrangements").and_then(Value::as_array_mut) {
        for a in a.iter_mut().filter_map(Value::as_object_mut) {
            a.remove("rocksmith");
        }
    }
    files.remove("manifest.yaml");
    Ok(Under {
        files,
        man,
        title,
        times,
        start,
        pcm: None,
    })
}

fn on_click(bars: &[&Bar], tab: &Tab, kind: &str) -> Under {
    let (pcm, start) = click(bars, tab.tempo);
    let title = format!("{} ({kind} tab, click)", tab.title);
    let (mut times, mut beats) = (vec![start], Vec::new());
    for (k, b) in bars.iter().enumerate() {
        for q in 0..b.time.0 {
            let t = times[times.len() - 1];
            beats.push(json!({"time": r3(t), "measure": if q == 0 { k as i64 + 1 } else { -1 }}));
            times.push(t + beat_of(b, tab.tempo));
        }
    }
    let timeline = json!({"version": 1, "beats": beats, "sections": []});
    let man = json!({
        "feedpak_version": "1.0.0",
        "title": title,
        "artist": tab.artist,
        "duration": r3(pcm.len() as f64 / RATE as f64),
        "arrangements": [],
        "stems": [{"id": "full", "file": "stems/full.ogg", "default": true}],
        "song_timeline": "song_timeline.json",
    });
    Under {
        files: Files::from([("song_timeline.json".into(), timeline.to_string().into_bytes())]),
        man: man.as_object().cloned().unwrap_or_default(),
        title,
        times,
        start: 0,
        pcm: Some(pcm),
    }
}

fn save(files: &Files, out: &Path) -> Result<(), String> {
    feedpak_export::write_zip(files, out, None).map_err(|e| format!("{} can't be saved: {e}", name_of(out)))
}

/// Put the tab onto a song and save it.
fn write(
    out: &Path,
    mut u: Under,
    bars: &[&Bar],
    tab: &Tab,
    stop: &AtomicBool,
    say: &dyn Fn(String, bool),
) -> Result<(), String> {
    let bass = tab.strings() < 6;
    let (kind, name) = if bass {
        ("bass", "Bass")
    } else {
        ("guitar", "Rhythm")
    };
    let mut c = chart(bars, &tab.tuning, &u.times, u.start, name);
    let mut parts = match u.man.remove("arrangements") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    // the recording's own pitch
    let cents = parts
        .iter()
        .filter_map(|a| a.get("centOffset"))
        .find(|c| c.as_f64().is_some_and(|c| c != 0.0))
        .cloned()
        .unwrap_or(json!(0));
    c.json["centOffset"] = cents.clone();
    let first = if bass { "bass" } else { "rhythm" };
    let free = |id: &String| {
        !parts.iter().any(|a| a["id"] == id.as_str())
            && !u.files.contains_key(&format!("arrangements/{id}.json"))
    };
    let id = std::iter::once(first.to_string())
        .chain((2..).map(|n| format!("{first}{n}")))
        .find(free)
        .unwrap_or_default();
    let file = format!("arrangements/{id}.json");
    let entry = json!({
        "id": id, "name": name, "file": file, "type": kind, "tuning": c.offsets, "capo": 0, "centOffset": cents,
    });
    u.files.insert(file, c.json.to_string().into_bytes());
    parts.insert(0, entry);
    let names: Vec<&str> = parts.iter().filter_map(|a| a["name"].as_str()).collect();
    let names = names.join(", ");
    u.man.insert("title".into(), u.title.clone().into());
    u.man.insert("arrangements".into(), parts.into());
    // JSON is valid YAML
    let man = serde_json::to_vec_pretty(&u.man).map_err(|e| e.to_string())?;
    u.files.insert("manifest.yaml".into(), man);
    if let Some(mut pcm) = u.pcm {
        say(
            format!("Click track at {} bpm with a one-bar count-in.", tab.tempo),
            true,
        );
        // the synth reads the part as the player will: from a pack
        // (not named as a song, or the library or sync could take it for one)
        let draft = out.with_extension("draft");
        let r = save(&u.files, &draft).and_then(|()| add_guitar(&draft, &id, &mut pcm, bass, stop));
        let _ = std::fs::remove_file(&draft);
        stopped(stop)?;
        match r {
            Ok(()) => say("A synth guitar plays the tab over a quiet click.".into(), true),
            Err(e) => say(format!("Click only, with no guitar: {e}"), false),
        }
        u.files.insert("stems/full.ogg".into(), ogg(&pcm)?);
    }
    stopped(stop)?;
    save(&u.files, out)?;
    say(
        format!("Parts: {names}; {} chords, {} single notes", c.chords, c.notes),
        true,
    );
    say(format!("Saved \"{}\" in your songs", u.title), true);
    Ok(())
}

pub fn make(
    tab: &Tab,
    stem: &str,
    o: &Options,
    keys: &Keys,
    stop: &AtomicBool,
    say: &dyn Fn(String, bool),
) -> Result<PathBuf, String> {
    let bars: Vec<&Bar> = play_order(&tab.bars).into_iter().map(|i| &tab.bars[i]).collect();
    let kind = if tab.strings() < 6 { "bass" } else { "guitar" };
    let found = match &o.recording {
        Some(r) => vec![r.clone()],
        None if o.click => Vec::new(),
        None => find_songs(&o.songs, stem, &tab.title, &tab.artist),
    };
    let base = if tab.artist.is_empty() {
        tab.title.clone()
    } else {
        format!("{} - {}", tab.artist, tab.title)
    };
    // the song's file; the same name spelled differently is the same song
    let place = |end: &str| {
        let safe: String = base
            .chars()
            .map(|c| {
                if r#"/\:*?"<>|"#.contains(c) || c.is_control() {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        let name = format!("{} ({kind} tab{end}).feedpak", safe.trim_matches([' ', '.']));
        let same = |p: &PathBuf| {
            p.extension().is_some_and(|e| e == "feedpak")
                && words(&p.file_stem().unwrap_or_default().to_string_lossy())
                    == words(name.trim_end_matches(".feedpak"))
        };
        let there = std::fs::read_dir(&o.songs)
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.path())
            .find(same);
        there.unwrap_or_else(|| o.songs.join(&name))
    };
    let kept = |out: &Path| {
        let there = out.exists() && !o.replace;
        if there {
            say(
                format!("{} is already in your songs, so it was left alone.", name_of(out)),
                true,
            );
        }
        there
    };
    for song in &found {
        let out = place("");
        if kept(&out) {
            return Ok(out);
        }
        match on_recording(song, &bars, tab, kind, keys, say) {
            Ok(u) => return write(&out, u, &bars, tab, stop, say).map(|()| out),
            Err(e) if o.recording.is_some() => return Err(e),
            Err(e) => say(format!("Tried {}: {e}", name_of(song)), false),
        }
        stopped(stop)?;
    }
    let out = place(", click");
    if kept(&out) {
        return Ok(out);
    }
    write(&out, on_click(&bars, tab, kind), &bars, tab, stop, say).map(|()| out)
}
