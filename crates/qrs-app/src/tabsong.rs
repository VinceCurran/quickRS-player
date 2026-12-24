//! Songs from printed guitar tabs: a tab (PDF, PNG or JPG) becomes a song in the song folder. The reading is the
//! qrs-tabs crate's; this runs it on each tab, on a thread, and keeps what it says. `AppState` holds it, so it carries
//! on whatever page is open. A tab comes in from the library's "Add a tab", dropped on the window, shared to quickRS
//! on Android (android.rs), or by Settings › Library's GUITAR TABS card (settings/tabs.rs), which also shows what was
//! read and the bars to check.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use qrs_formats::Keys;

pub const TAB_FILES: [&str; 4] = ["pdf", "png", "jpg", "jpeg"];
pub const SONG_FILES: [&str; 2] = ["psarc", "feedpak"];

/// How a run is going, or how the last one went.
#[derive(Clone, Default)]
pub struct Work {
    pub done: usize,
    pub failed: usize,
    /// The songs made, or found already made.
    pub songs: Vec<PathBuf>,
    /// It ended (every tab read, or stopped).
    pub finished: bool,
    /// What was said, a line each, and whether it's fine (false: something to look at).
    pub log: Vec<(String, bool)>,
    /// Why the last tab that failed did.
    pub why: String,
}

#[derive(Default)]
pub struct Tabs {
    pub files: Vec<PathBuf>,
    /// The recording for the tab, chosen by hand (else one is looked up by title).
    pub song: Option<PathBuf>,
    pub replace: bool,
    running: bool,
    stop: Arc<AtomicBool>,
    work: Arc<Mutex<Work>>,
    /// Tabs brought in while others were being read.
    waiting: Vec<PathBuf>,
    /// When the player was last told it's still at it.
    told: Option<Instant>,
}

fn lock(m: &Mutex<Work>) -> MutexGuard<'_, Work> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A tab by its file name.
pub fn is_tab(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TAB_FILES.contains(&e.to_lowercase().as_str()))
}

impl Tabs {
    pub fn running(&self) -> bool {
        self.running
    }

    pub fn work(&self) -> Work {
        lock(&self.work).clone()
    }

    /// Takes the tabs among `files`; whether there were any.
    pub fn add(&mut self, files: &[PathBuf]) -> bool {
        let tabs: Vec<PathBuf> = files.iter().filter(|f| is_tab(f)).cloned().collect();
        if tabs.is_empty() || self.running {
            return false;
        }
        self.files = tabs;
        self.song = None;
        *lock(&self.work) = Work::default();
        true
    }

    /// Tabs to read after the ones being read now.
    pub fn queue(&mut self, files: &[PathBuf]) {
        self.waiting.extend(files.iter().filter(|f| is_tab(f)).cloned());
    }

    pub fn take_waiting(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.waiting)
    }

    /// Read the tabs chosen, on a thread, into songs in `to`; `wake` after each line it says.
    pub fn start(&mut self, to: PathBuf, keys: Keys, wake: impl Fn() + Send + 'static) -> Result<(), String> {
        if self.running {
            return Err("Still reading the tabs before".into());
        }
        if self.files.is_empty() {
            return Err("Choose a tab first".into());
        }
        *lock(&self.work) = Work::default();
        // (a flag of its own each time, so stopping one run can't be undone by the next)
        self.stop = Arc::new(AtomicBool::new(false));
        // one recording belongs to one tab
        let recording = self.song.clone().filter(|_| self.files.len() == 1);
        let (files, replace) = (self.files.clone(), self.replace);
        let (stop, work) = (self.stop.clone(), self.work.clone());
        std::thread::Builder::new()
            .name("qrs-tabs".into())
            .spawn(move || {
                let say = |s: String, ok: bool| {
                    lock(&work).log.push((s, ok));
                    wake();
                };
                for f in &files {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let o = qrs_tabs::Options {
                        songs: to.clone(),
                        recording: recording.clone(),
                        // (on Android nothing could open it from the app's own folder)
                        gp: (!cfg!(target_os = "android")).then(|| f.with_extension("gp")),
                        replace,
                        ..Default::default()
                    };
                    // (a file no one has seen before mustn't end the run, or leave it running for ever)
                    let one = || qrs_tabs::make(f, &o, &keys, &stop, &say);
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(one))
                        .unwrap_or_else(|_| Err("Something in this file can't be read".into()));
                    let mut w = lock(&work);
                    w.done += 1;
                    match r {
                        Ok(song) => w.songs.push(song),
                        Err(_) if stop.load(Ordering::Relaxed) => {}
                        Err(e) => {
                            w.failed += 1;
                            w.log.push((e.clone(), false));
                            w.why = e;
                        }
                    }
                }
                lock(&work).finished = true;
                wake();
            })
            .map_err(|e| format!("Couldn't start reading: {e}"))?;
        self.running = true;
        Ok(())
    }

    /// Every few seconds while it reads: what to say (the messages go away by themselves).
    pub fn still_at(&mut self) -> Option<String> {
        if !self.running || self.told.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return None;
        }
        self.told = Some(Instant::now());
        let n = self.files.len();
        Some(match n {
            1 => "Making a song from your tab\u{2026}".to_string(),
            _ => format!(
                "Making songs from your tabs: {} of {n}\u{2026}",
                (lock(&self.work).done + 1).min(n)
            ),
        })
    }

    /// Stop after the step it's on.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// How a run ended, once.
    pub fn poll(&mut self) -> Option<Work> {
        if !self.running || !lock(&self.work).finished {
            return None;
        }
        self.running = false;
        Some(self.work())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tabs_are_taken() {
        let mut k = Tabs::default();
        assert!(!k.add(&[PathBuf::from("a.psarc")]));
        let some = ["a.PDF", "b.txt", "c.png"].map(PathBuf::from);
        assert!(k.add(&some));
        assert_eq!(k.files, [PathBuf::from("a.PDF"), PathBuf::from("c.png")]);
        k.queue(&some);
        assert_eq!(k.take_waiting().len(), 2);
        assert!(k.take_waiting().is_empty());
    }

    #[test]
    fn nothing_starts_without_a_tab() {
        let mut k = Tabs::default();
        assert!(k.start(PathBuf::new(), Keys::default(), || {}).is_err());
        assert!(!k.running() && k.poll().is_none());
    }

    #[test]
    fn a_file_that_is_no_tab_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x.pdf");
        std::fs::write(&f, b"nothing").unwrap();
        let mut k = Tabs::default();
        assert!(k.add(&[f]));
        k.start(dir.path().into(), Keys::default(), || {}).unwrap();
        let w = loop {
            if let Some(w) = k.poll() {
                break w;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(w.failed == 1 && w.songs.is_empty() && !w.why.is_empty());
    }

    #[test]
    fn a_tabs_song_is_one_that_sync_shares() {
        let dir = tempfile::tempdir().unwrap();
        let tab = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../qrs-tabs/tests/drawn/files.png"
        );
        let copy = dir.path().join("files.png");
        std::fs::copy(tab, &copy).unwrap();
        let songs = dir.path().join("songs");
        std::fs::create_dir(&songs).unwrap();
        let mut k = Tabs::default();
        assert!(k.add(&[copy]));
        k.start(songs.clone(), Keys::default(), || {}).unwrap();
        let w = loop {
            // (nothing half made is taken for a song meanwhile)
            for f in std::fs::read_dir(&songs).unwrap().flatten() {
                assert!(!f.file_name().to_string_lossy().contains("draft.feedpak"));
            }
            if let Some(w) = k.poll() {
                break w;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut shared = qrs_sync::songs::Songs::load(dir.path().join("sync.json"));
        assert!(shared.refresh(&[songs], &[], &|| true));
        let names: Vec<_> = shared.list().into_iter().map(|s| s.name).collect();
        assert_eq!(w.songs.len(), 1);
        assert_eq!(names, [w.songs[0].file_name().unwrap().to_str().unwrap()]);
    }
}
