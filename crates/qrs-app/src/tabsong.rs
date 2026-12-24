//! Songs from printed guitar tabs: a tab (PDF, PNG or JPG) becomes a Guitar Pro .gp file next to it and a .feedpak in
//! the song folder. The reading is done by tools/tab2gp, a Python program shipped in a `tab2gp` folder beside this
//! one; this runs it on each tab, on a thread, and keeps what it says. `AppState` holds it, so it carries on with
//! Settings closed; Settings › Library's GUITAR TABS card (settings/tabs.rs) starts it and shows how it goes.

#![cfg_attr(target_os = "android", allow(dead_code))]

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

pub const TAB_FILES: [&str; 4] = ["pdf", "png", "jpg", "jpeg"];
pub const SONG_FILES: [&str; 2] = ["psarc", "feedpak"];

/// How a run is going, or how the last one went.
#[derive(Clone, Default)]
pub struct Work {
    pub done: usize,
    pub made: usize,
    pub failed: usize,
    /// It ended (every tab read, or stopped).
    pub finished: bool,
    /// What tab2gp said, a line each, and whether it's fine (false: something to look at).
    pub log: Vec<(String, bool)>,
}

#[derive(Default)]
pub struct Tabs {
    pub files: Vec<PathBuf>,
    /// The recording for the tab, chosen by hand (else tab2gp looks it up by title).
    pub song: Option<PathBuf>,
    pub replace: bool,
    running: bool,
    stop: Arc<AtomicBool>,
    work: Arc<Mutex<Work>>,
}

fn lock(m: &Mutex<Work>) -> MutexGuard<'_, Work> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// tab2gp.py: $QRS_TAB2GP, beside this program (in Resources on a Mac), or in the source tree (a build run from target/).
pub fn find_tool() -> Option<PathBuf> {
    let exe = exe_dir();
    let mut at: Vec<PathBuf> = std::env::var_os("QRS_TAB2GP")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    at.push(exe.join("tab2gp/tab2gp.py"));
    // (in quickRS.app the programs are in Contents/MacOS, and codesign wants everything else out of there)
    if cfg!(target_os = "macos") {
        at.push(exe.join("../Resources/tab2gp/tab2gp.py"));
    }
    at.extend(
        exe.ancestors()
            .skip(1)
            .take(3)
            .map(|d| d.join("tools/tab2gp/tab2gp.py")),
    );
    at.into_iter().find(|p| p.is_file())
}

/// A tab by its file name.
pub fn is_tab(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TAB_FILES.contains(&e.to_lowercase().as_str()))
}

/// tab2gp's arguments for one tab.
fn arguments(file: &Path, song: Option<&Path>, replace: bool) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    if replace {
        a.push("--force".into());
    }
    if let Some(s) = song {
        a.push("--song".into());
        a.push(s.into());
    }
    a.push("--".into()); // (a file name can begin with a dash)
    a.push(file.into());
    a
}

/// A line that asks for a look: shown in red.
fn warns(s: &str) -> bool {
    let s = s.trim_start();
    s.starts_with('!') || s.starts_with("bar ") || s.starts_with("Check these bars")
}

fn run_one(
    tool: &Path,
    file: &Path,
    song: Option<&Path>,
    replace: bool,
    stop: &AtomicBool,
    say: &dyn Fn(String, bool),
) -> bool {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let mut cmd = Command::new(python);
    cmd.args(["-B", "-u"])
        .arg(tool)
        .args(arguments(file, song, replace))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    // the quickrs-cli that came with this program reads the songs and plays the synth guitar
    let cli = exe_dir().join(if cfg!(windows) { "quickrs-cli.exe" } else { "quickrs-cli" });
    if cli.is_file() {
        cmd.env("QRS_CLI", cli);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            say(format!("{python} could not be started: {e}"), false);
            return false;
        }
    };
    let err = child.stderr.take();
    let errors = std::thread::spawn(move || {
        err.map(|e| {
            BufReader::new(e)
                .lines()
                .map_while(Result::ok)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    });
    if let Some(out) = child.stdout.take() {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if stop.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            if !l.trim().is_empty() {
                let ok = !warns(&l);
                say(l, ok);
            }
        }
    }
    let ok = child.wait().is_ok_and(|s| s.success());
    let errors = errors.join().unwrap_or_default();
    if !ok && !stop.load(Ordering::Relaxed) {
        // a message is one line; of a crash only the last line says what happened
        if let Some(l) = errors.iter().rev().find(|l| !l.trim().is_empty()) {
            say(l.clone(), false);
        }
    }
    ok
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

    /// Read the tabs chosen, on a thread; `wake` after each line it says.
    pub fn start(&mut self, wake: impl Fn() + Send + 'static) -> Result<(), String> {
        if self.running {
            return Err("Still reading the tabs before".into());
        }
        if self.files.is_empty() {
            return Err("Choose a tab first".into());
        }
        let tool = find_tool().ok_or("The tab reader is missing: the tab2gp folder goes next to quickRS")?;
        *lock(&self.work) = Work::default();
        // (a flag of its own each time, so stopping one run can't be undone by the next)
        self.stop = Arc::new(AtomicBool::new(false));
        // one recording belongs to one tab
        let song = self.song.clone().filter(|_| self.files.len() == 1);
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
                    let ok = run_one(&tool, f, song.as_deref(), replace, &stop, &say);
                    let mut w = lock(&work);
                    w.done += 1;
                    if ok {
                        w.made += 1;
                    } else {
                        w.failed += 1;
                    }
                }
                lock(&work).finished = true;
                wake();
            })
            .map_err(|e| format!("Couldn't start reading: {e}"))?;
        self.running = true;
        Ok(())
    }

    /// Stop at the next thing the reader says.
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
    fn what_tab2gp_is_asked() {
        let f = Path::new("/t/-odd name.pdf");
        assert_eq!(arguments(f, None, false), ["--", "/t/-odd name.pdf"]);
        assert_eq!(
            arguments(f, Some(Path::new("/s/a b.psarc")), true),
            ["--force", "--song", "/s/a b.psarc", "--", "/t/-odd name.pdf"]
        );
    }

    #[test]
    fn only_tabs_are_taken_and_warnings_stand_out() {
        let mut k = Tabs::default();
        assert!(!k.add(&[PathBuf::from("a.psarc")]));
        assert!(k.add(&[
            PathBuf::from("a.PDF"),
            PathBuf::from("b.txt"),
            PathBuf::from("c.png")
        ]));
        assert_eq!(k.files, [PathBuf::from("a.PDF"), PathBuf::from("c.png")]);
        assert!(
            warns("  bar 3: rhythm adds up to 5 beats, not 4") && warns("! no tempo") && !warns("Saved x.gp")
        );
    }

    #[test]
    fn nothing_starts_without_a_tab() {
        let mut k = Tabs::default();
        assert!(k.start(|| {}).is_err());
        assert!(!k.running() && k.poll().is_none());
    }
}
