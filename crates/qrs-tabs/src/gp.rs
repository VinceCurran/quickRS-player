//! The bars as a Guitar Pro file (a zip with the score as XML in it).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use crate::bars::{Bar, Beat, Frac, Hopo, Signs, Slide, frac, whole};

pub struct Score<'a> {
    pub bars: &'a [Bar],
    /// MIDI notes, low string first.
    pub tuning: &'a [i32],
    pub tempo: u32,
    pub title: &'a str,
    pub artist: &'a str,
}

fn cdata(s: &str) -> String {
    format!("<![CDATA[{}]]>", s.replace("]]>", ""))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A length's name, and whether it's dotted.
fn length_name(d: Frac) -> (&'static str, bool) {
    let names = [
        (whole(4), "Whole"),
        (whole(2), "Half"),
        (whole(1), "Quarter"),
        (frac(1, 2), "Eighth"),
        (frac(1, 4), "16th"),
    ];
    names
        .iter()
        .find_map(|(l, n)| {
            let dotted = *l * frac(3, 2) == d;
            (dotted || *l == d).then_some((*n, dotted))
        })
        .unwrap_or(("32nd", d == frac(3, 16)))
}

/// Each length used, numbered as it's first met.
#[derive(Default)]
struct Rhythms {
    ids: HashMap<(Frac, Option<(i64, i64)>), usize>,
    xml: String,
}

impl Rhythms {
    fn of(&mut self, c: Option<&Beat>) -> usize {
        let key = c.map_or((whole(4), None), |c| (c.drawn.unwrap_or(c.dur), c.group));
        let next = self.ids.len();
        *self.ids.entry(key).or_insert_with(|| {
            let (name, dotted) = length_name(key.0);
            let dot = if dotted { "<AugmentationDot count=\"1\"/>" } else { "" };
            let _ = match key.1 {
                Some((n, m)) => write!(
                    self.xml,
                    "<Rhythm id=\"{next}\"><NoteValue>{name}</NoteValue>{dot}<PrimaryTuplet num=\"{n}\" den=\"{m}\"/></Rhythm>"
                ),
                None => write!(
                    self.xml,
                    "<Rhythm id=\"{next}\">{dot}<NoteValue>{name}</NoteValue></Rhythm>"
                ),
            };
            next
        })
    }
}

type Boxes = HashMap<(String, Vec<i32>), usize>;

/// The chord boxes of the track, and a number for each shape.
fn diagrams(bars: &[Bar], strings: usize) -> (Boxes, String) {
    let (mut ids, mut xml) = (Boxes::new(), String::new());
    // (Rank is Guitar Pro's own word for the ring finger)
    let hand = ["Index", "Middle", "Rank", "Pinky"];
    for h in bars
        .iter()
        .flat_map(|b| &b.beats)
        .filter_map(|c| c.shape.as_ref())
    {
        let key = (h.name.clone(), h.frets.clone());
        if !h.first || ids.contains_key(&key) {
            continue;
        }
        let on = || h.frets.iter().copied().filter(|f| *f > 0);
        let (lo, hi) = (on().min().unwrap_or(0), on().max().unwrap_or(0));
        let base = if hi > 4 && !h.frets.contains(&0) {
            lo - 1
        } else {
            0
        };
        let id = ids.len();
        ids.insert(key, id);
        let _ = write!(
            xml,
            "<Item id=\"{id}\" name=\"{}\"><Diagram stringCount=\"{strings}\" fretCount=\"{}\" baseFret=\"{base}\">",
            escape(&h.name),
            (hi - base).max(5)
        );
        for (s, f) in h.frets.iter().enumerate().filter(|(_, f)| **f >= 0) {
            let _ = write!(xml, "<Fret string=\"{s}\" fret=\"{}\"/>", f - base);
        }
        xml.push_str("<Fingering>");
        for (s, (f, g)) in h.frets.iter().zip(&h.fingers).enumerate() {
            if let Some(g) = usize::try_from(g - 1).ok().and_then(|g| hand.get(g)) {
                let _ = write!(
                    xml,
                    "<Position finger=\"{g}\" fret=\"{}\" string=\"{s}\"/>",
                    f - base
                );
            }
        }
        xml.push_str("</Fingering>");
        for p in ["ShowName", "ShowDiagram", "ShowFingering"] {
            let _ = write!(xml, "<Property name=\"{p}\" type=\"bool\" value=\"true\"/>");
        }
        xml.push_str("</Diagram></Item>");
    }
    if !ids.is_empty() {
        xml = format!("<Property name=\"DiagramCollection\"><Items>{xml}</Items></Property>");
    }
    (ids, xml)
}

fn on(name: &str) -> String {
    format!("<Property name=\"{name}\"><Enable/></Property>")
}

/// Hammer-ons, slides and bends as Guitar Pro note properties.
fn signs(fx: &Signs) -> String {
    let mut s = String::new();
    if fx.hopo.is_some() {
        s += &on("HopoOrigin");
    }
    if fx.from.is_some() {
        s += &on("HopoDestination");
    }
    let flags = match fx.slide {
        Some(Slide::Shift) => 1,
        Some(Slide::Legato) => 2,
        None => 0,
    } + fx.out.map_or(0, |up| if up { 8 } else { 4 })
        + fx.into.map_or(0, |below| if below { 16 } else { 32 });
    if flags > 0 {
        let _ = write!(s, "<Property name=\"Slide\"><Flags>{flags}</Flags></Property>");
    }
    if let Some(b) = fx.bend {
        let v = b.to * 50.0; // 100 is a whole step
        let mut points = vec![
            ("OriginValue", if b.pre { v } else { 0.0 }),
            ("OriginOffset", 0.0),
        ];
        if b.release {
            points.extend([
                ("MiddleValue", v),
                ("MiddleOffset1", 25.0),
                ("MiddleOffset2", 50.0),
                ("DestinationValue", 0.0),
                ("DestinationOffset", 100.0),
            ]);
        } else {
            points.extend([
                ("DestinationValue", v),
                ("DestinationOffset", if b.pre { 100.0 } else { 50.0 }),
            ]);
        }
        s += &on("Bended");
        for (k, x) in points {
            let _ = write!(s, "<Property name=\"Bend{k}\"><Float>{x:.6}</Float></Property>");
        }
    }
    s
}

const STEPS: [(&str, &str); 12] = [
    ("C", ""),
    ("D", "b"),
    ("D", ""),
    ("E", "b"),
    ("E", ""),
    ("F", ""),
    ("G", "b"),
    ("G", ""),
    ("A", "b"),
    ("A", ""),
    ("B", "b"),
    ("B", ""),
];

fn automation(kind: &str, value: &str) -> String {
    format!(
        "<Automation><Type>{kind}</Type><Linear>false</Linear><Bar>0</Bar><Position>0</Position>\
         <Visible>true</Visible><Value>{value}</Value></Automation>"
    )
}

pub fn score_xml(s: &Score) -> String {
    let n = s.tuning.len();
    let (boxes, collection) = diagrams(s.bars, n);
    let mut rhythms = Rhythms::default();
    let (mut masters, mut bars, mut voices) = (String::new(), String::new(), String::new());
    let (mut beats, mut beat_count) = (String::new(), 0);
    let (mut notes, mut note_count) = (String::new(), 0);
    let bass = n < 6;
    for (i, b) in s.bars.iter().enumerate() {
        let mut ids: Vec<String> = Vec::new();
        let all: Vec<Option<&Beat>> = if b.beats.is_empty() {
            vec![None]
        } else {
            b.beats.iter().map(Some).collect()
        };
        for c in all {
            let id = beat_count;
            beat_count += 1;
            ids.push(id.to_string());
            let r = rhythms.of(c);
            let Some(c) = c.filter(|c| !c.notes.is_empty()) else {
                let _ = write!(
                    beats,
                    "<Beat id=\"{id}\"><Dynamic>MF</Dynamic><Rhythm ref=\"{r}\"/></Beat>"
                );
                continue;
            };
            let mut sorted: Vec<_> = c.notes.iter().collect();
            sorted.sort_by_key(|t| std::cmp::Reverse(t.line));
            let mut own: Vec<String> = Vec::new();
            for t in sorted {
                let string = n - 1 - t.line;
                let fret = t.fret.unwrap_or(0);
                let midi = s.tuning[string] + fret;
                let k = note_count;
                note_count += 1;
                own.push(k.to_string());
                let (step, acc) = STEPS[midi.rem_euclid(12) as usize];
                let pitch = format!(
                    "<Pitch><Step>{step}</Step><Accidental>{acc}</Accidental><Octave>{}</Octave></Pitch>",
                    midi.div_euclid(12) - 1
                );
                let rings = c.rings.contains(&t.line);
                let _ = write!(notes, "<Note id=\"{k}\">");
                if c.tie || rings {
                    let _ = write!(notes, "<Tie origin=\"{rings}\" destination=\"{}\"/>", c.tie);
                }
                if c.ghost {
                    notes += "<AntiAccent>Normal</AntiAccent>";
                }
                if c.stacc {
                    notes += "<Accent>1</Accent>";
                }
                let _ = write!(
                    notes,
                    "<Properties><Property name=\"ConcertPitch\">{pitch}</Property><Property name=\"Fret\"><Fret>{fret}\
                     </Fret></Property><Property name=\"Midi\"><Number>{midi}</Number></Property>{}{}<Property \
                     name=\"String\"><String>{string}</String></Property><Property name=\"TransposedPitch\">{pitch}\
                     </Property></Properties></Note>",
                    if t.fret.is_none() {
                        on("Muted")
                    } else {
                        String::new()
                    },
                    signs(&t.signs),
                );
            }
            let chord = c
                .shape
                .as_ref()
                .filter(|h| h.first)
                .and_then(|h| boxes.get(&(h.name.clone(), h.frets.clone())))
                .map(|k| format!("<Chord>{k}</Chord>"))
                .unwrap_or_default();
            let _ = write!(
                beats,
                "<Beat id=\"{id}\"><Dynamic>MF</Dynamic><Rhythm ref=\"{r}\"/>{chord}<Notes>{}</Notes></Beat>",
                own.join(" ")
            );
        }
        let _ = write!(
            voices,
            "<Voice id=\"{i}\"><Beats>{}</Beats></Voice>",
            ids.join(" ")
        );
        let clef = if bass { "F4" } else { "G2" };
        let _ = write!(
            bars,
            "<Bar id=\"{i}\"><Clef>{clef}</Clef><Voices>{i} -1 -1 -1</Voices></Bar>"
        );
        let _ = write!(
            masters,
            "<MasterBar><Key><AccidentalCount>0</AccidentalCount><Mode>Major</Mode><TransposeAs>Sharps</TransposeAs>\
             </Key><Time>{}/{}</Time><Bars>{i}</Bars>",
            b.time.0, b.time.1
        );
        if b.start || b.end.is_some() {
            let _ = write!(
                masters,
                "<Repeat start=\"{}\" end=\"{}\" count=\"{}\"/>",
                b.start,
                b.end.is_some(),
                b.end.unwrap_or(0)
            );
        }
        if let Some(a) = b.alt.as_ref().filter(|a| !a.is_empty()) {
            let a: Vec<String> = a.iter().map(u32::to_string).collect();
            let _ = write!(masters, "<AlternateEndings>{}</AlternateEndings>", a.join(" "));
        }
        masters += "</MasterBar>";
    }
    let what = if bass { "Bass" } else { "Guitar" };
    let program = if bass { 33 } else { 27 };
    let icon = if bass { 5 } else { 4 };
    let name = cdata(what);
    let tuning: Vec<String> = s.tuning.iter().map(i32::to_string).collect();
    let tuning = tuning.join(" ");
    let tempo = automation("Tempo", &format!("{} 2", s.tempo));
    let sound = automation("Sound", &cdata(&format!("Midi/{program};{what};Factory")));
    let (title, artist, rhythms) = (cdata(s.title), cdata(s.artist), rhythms.xml);
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF><GPVersion>8.1.3</GPVersion><GPRevision required="12024" recommended="13000">13007</GPRevision><Encoding><EncodingDescription>GP8</EncodingDescription></Encoding>
<Score><Title>{title}</Title><SubTitle></SubTitle><Artist>{artist}</Artist><Album></Album><ScoreSystemsDefaultLayout>4</ScoreSystemsDefaultLayout><ScoreSystemsLayout></ScoreSystemsLayout><ScoreZoomPolicy>Value</ScoreZoomPolicy><ScoreZoom>1</ScoreZoom><MultiVoice>0</MultiVoice></Score>
<MasterTrack><Tracks>0</Tracks><Automations>{tempo}</Automations></MasterTrack>
<Tracks><Track id="0"><Name>{name}</Name><ShortName>{name}</ShortName><Color>200 0 0</Color><SystemsDefautLayout>4</SystemsDefautLayout><SystemsLayout></SystemsLayout><PalmMute>0</PalmMute><PlayingStyle>StringedPick</PlayingStyle><UseOneChannelPerString/><IconId>{icon}</IconId>
<InstrumentSet><Name>Electric {what}</Name><Type>electric{what}</Type><LineCount>5</LineCount><Elements><Element><Name>Pitched</Name><Type>pitched</Type><SoundbankName></SoundbankName><Articulations><Articulation><Name></Name><StaffLine>0</StaffLine><Noteheads>noteheadBlack noteheadHalf noteheadWhole</Noteheads><TechniquePlacement>outside</TechniquePlacement><TechniqueSymbol></TechniqueSymbol><InputMidiNumbers></InputMidiNumbers><OutputRSESound></OutputRSESound><OutputMidiNumber>0</OutputMidiNumber></Articulation></Articulations></Element></Elements></InstrumentSet>
<Transpose><Chromatic>0</Chromatic><Octave>-1</Octave></Transpose><RSE><ChannelStrip version="E56"><Parameters>0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 1 0.5 0.5 0.8 0.5 0.5 0.5</Parameters></ChannelStrip></RSE><ForcedSound>-1</ForcedSound>
<MidiConnection><Port>0</Port><PrimaryChannel>0</PrimaryChannel><SecondaryChannel>1</SecondaryChannel><ForeOneChannelPerString>false</ForeOneChannelPerString></MidiConnection><PlaybackState>Default</PlaybackState><AudioEngineState>MIDI</AudioEngineState><Lyrics dispatched="true"></Lyrics>
<Staves><Staff><Properties><Property name="CapoFret"><Fret>0</Fret></Property><Property name="FretCount"><Fret>24</Fret></Property><Property name="Tuning"><Pitches>{tuning}</Pitches><Instrument>{what}</Instrument><Label></Label><LabelVisible>true</LabelVisible></Property>{collection}</Properties></Staff></Staves>
<Sounds><Sound><Name>{name}</Name><Label>{name}</Label><Path>Midi/{program}</Path><Role>Factory</Role><MIDI><LSB>0</LSB><MSB>0</MSB><Program>{program}</Program></MIDI></Sound></Sounds><Automations>{sound}</Automations></Track></Tracks>
<MasterBars>{masters}</MasterBars>
<Bars>{bars}</Bars>
<Voices>{voices}</Voices>
<Beats>{beats}</Beats>
<Notes>{notes}</Notes>
<Rhythms>{rhythms}</Rhythms></GPIF>"#
    )
}

pub fn write(out: &Path, s: &Score) -> Result<(), String> {
    let bad = |e: &dyn std::fmt::Display| format!("{} can't be saved: {e}", out.display());
    let o = zip::write::SimpleFileOptions::default();
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let xml = score_xml(s);
    let files: [(&str, &[u8]); 5] = [
        ("VERSION", include_bytes!("gp/VERSION")),
        ("Content/BinaryStylesheet", include_bytes!("gp/BinaryStylesheet")),
        (
            "Content/LayoutConfiguration",
            include_bytes!("gp/LayoutConfiguration"),
        ),
        (
            "Content/PartConfiguration",
            include_bytes!("gp/PartConfiguration"),
        ),
        ("Content/score.gpif", xml.as_bytes()),
    ];
    for (name, data) in files {
        z.start_file(name, o).map_err(|e| bad(&e))?;
        z.write_all(data).map_err(|e| bad(&e))?;
    }
    let data = z.finish().map_err(|e| bad(&e))?.into_inner();
    std::fs::write(out, data).map_err(|e| bad(&e))
}

/// Which kind of slur a note starts, for a listing.
pub(crate) fn hopo(h: Hopo) -> &'static str {
    match h {
        Hopo::Hammer => "ho",
        Hopo::Pull => "po",
    }
}
