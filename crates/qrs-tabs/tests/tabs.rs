//! Small drawn tabs (no song's) read back, and made into songs. The pictures are tools/tab2gp/test_marks.py's.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use qrs_formats::Keys;
use qrs_formats::feedpak::FeedpakPackage;
use qrs_tabs::{Options, make, read};

fn drawn(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/drawn")
        .join(name)
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn drawn_tabs_are_read_back() {
    let mut n = 0;
    for f in std::fs::read_dir(drawn("")).unwrap().flatten() {
        let f = f.path();
        if f.extension().is_none_or(|e| e != "png") {
            continue;
        }
        n += 1;
        let tab = read(&f, &Options::default(), &never()).unwrap();
        let want = std::fs::read_to_string(f.with_extension("txt")).unwrap();
        assert_eq!(tab.dump(), want.replace("\r\n", "\n"), "{}", f.display());
    }
    assert!(n > 15);
}

fn song(from: &Path, o: &Options) -> (Result<PathBuf, String>, String) {
    let said = Mutex::new(String::new());
    let say = |s: String, _| {
        let mut all = said.lock().unwrap();
        all.push_str(&s);
        all.push('\n');
    };
    let r = make(from, o, &Keys::default(), &never(), &say);
    (r, said.into_inner().unwrap())
}

#[test]
fn a_tab_becomes_a_song_and_lines_up_with_one() {
    let dir = tempfile::tempdir().unwrap();
    let o = Options {
        songs: dir.path().into(),
        gp: Some(dir.path().join("files.gp")),
        ..Default::default()
    };
    let (r, said) = song(&drawn("files.png"), &o);
    let made = r.unwrap();
    assert!(said.contains("A synth guitar plays the tab"), "{said}");
    assert_eq!(made, dir.path().join("files (guitar tab, click).feedpak"));
    let mut p = FeedpakPackage::open(&made).unwrap();
    assert!(p.problems.is_empty());
    let info = p.arrangements[0].clone();
    let a = p.load(&info, 1.0).unwrap();
    // the repeat is played through: six beats, twice
    assert_eq!(a.notes.len(), 12);
    let first = a.notes[0].time;
    assert!(
        (a.notes[6].time - first - 2.0).abs() < 0.002 && a.notes[5].bend == 2.0 && a.notes[3].slide_to == 9
    );
    let full = p.read("stems/full.ogg").unwrap();
    let pcm = qrs_audio::decode::decode_vorbis(&full).unwrap();
    assert!((pcm.duration() - p.duration()).abs() < 0.05);
    assert!(
        std::fs::read(dir.path().join("files.gp"))
            .unwrap()
            .starts_with(b"PK")
    );
    // nothing half made is left, and the same tab again finds its song
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    let (again, said) = song(&drawn("files.png"), &o);
    assert!(again.unwrap() == made && said.contains("left alone"), "{said}");
    // onto that song as if it were the recording
    let o = Options {
        recording: Some(made),
        gp: None,
        ..o
    };
    let (r, said) = song(&drawn("files.png"), &o);
    // (two bars alike: there's no telling which is the first)
    assert!(r.is_err() || said.contains("tab bar 1 is song bar 1"), "{said}");
}

#[test]
fn a_stopped_job_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let o = Options {
        songs: dir.path().into(),
        ..Default::default()
    };
    let stop = AtomicBool::new(true);
    assert!(make(&drawn("files.png"), &o, &Keys::default(), &stop, &|_, _| {}).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// A one-page PDF: some lines of text, and a grey picture when there is one.
fn pdf(lines: &[&str], picture: Option<&Path>) -> Vec<u8> {
    let mut page = String::from("BT /F 12 Tf 40 800 Td ");
    for l in lines {
        page += &format!("({l}) Tj 0 -20 Td ");
    }
    page += "ET ";
    let (mut w, mut h, mut px) = (1, 1, vec![255]);
    if let Some(p) = picture {
        let g = image::open(p).unwrap().to_luma8();
        (w, h) = g.dimensions();
        px = g.into_raw();
        page += "q 550 0 0 115 20 500 cm /I Do Q";
    }
    let objects: Vec<Vec<u8>> = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".into(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>/XObject<</I 6 0 R>>>>>>".into(),
        format!("<</Length {}>>stream\n{page}\nendstream", page.len()).into_bytes(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".into(),
        [
            format!("<</Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/DeviceGray/BitsPerComponent 8/Length {}>>stream\n", px.len()).into_bytes(),
            px,
            b"\nendstream".into(),
        ]
        .concat(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut at = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).bytes());
    for a in &at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF",
            at.len() + 1
        )
        .bytes(),
    );
    out
}

#[test]
fn a_pdf_gives_its_picture_title_and_tuning() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.pdf");
    let head = "\\(1\\) OFFICIAL MY SONG CHORDS & TABS by The Band @ Ultimate-Guitar.Com";
    let lines = [head, "My Song", "The Band", "Tuning: D A D G B E"];
    std::fs::write(&f, pdf(&lines, Some(&drawn("plain-0.png")))).unwrap();
    let tab = read(&f, &Options::default(), &never()).unwrap();
    assert_eq!((tab.title.as_str(), tab.artist.as_str()), ("My Song", "The Band"));
    assert_eq!(tab.tuning(), [38, 45, 50, 55, 59, 64]);
    assert_eq!(
        tab.dump(),
        std::fs::read_to_string(drawn("plain-0.txt"))
            .unwrap()
            .replace("\r\n", "\n")
    );
}

#[test]
fn words_are_no_tab_and_rubbish_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.pdf");
    std::fs::write(
        &f,
        pdf(
            &["C        G", "Some words to sing", "Am       F", "and some more"],
            None,
        ),
    )
    .unwrap();
    assert!(read(&f, &Options::default(), &never()).is_err());
    std::fs::write(&f, b"%PDF-1.4 and nothing after").unwrap();
    assert!(read(&f, &Options::default(), &never()).is_err());
    std::fs::write(&f, b"").unwrap();
    assert!(read(&f, &Options::default(), &never()).is_err());
}
