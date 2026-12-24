//! Syncing with quickRS on your other devices, as the app runs it: the service (`qrs_sync`) started and stopped by
//! its switch, and what it needs of the app.
//!
//! config.json and userdata.json belong to the window's thread, so sync's changes to them come here as jobs and run
//! between frames (`AppState::sync_step`); progress.json's go to its writer thread, reviews.json's to its store. A job
//! the window doesn't get to in `WAIT` (the app put away on a tablet) is dropped, never run later.
//!
//! config.json: `sync_on` (off at first), and what to sync, each on at first: `sync_songs`, `sync_scores`,
//! `sync_settings`. These stay on the device, so each one chooses for itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use qrs_library::{Config, UserData, config};
use qrs_sync::service::{FileJob, Host, Places, Service, State, Status, What};
use qrs_ui::theme::{self, ThemeName};
use serde_json::{Map, Value};

use crate::player::{history, progress};
use crate::state::{AppState, AudioMode};

pub const ON: &str = "sync_on";
pub const SONGS: &str = "sync_songs";
pub const SCORES: &str = "sync_scores";
pub const SETTINGS: &str = "sync_settings";

/// How long a job waits for the window's thread.
const WAIT: Duration = Duration::from_secs(10);

/// What to sync, as config.json has it.
pub fn what(c: &Config) -> What {
    What {
        songs: c.bool(SONGS, true),
        scores: c.bool(SCORES, true),
        settings: c.bool(SETTINGS, true),
    }
}

/// A job for the window's thread, taken by whoever gets to it first: the window, or sync giving up on it.
struct Ticket<T> {
    job: Mutex<Option<FileJob<T>>>,
    done: Sender<Result<(), String>>,
}

enum Job {
    Userdata(Arc<Ticket<UserData>>),
    Config(Arc<Ticket<Config>>),
    Songs(usize, PathBuf),
}

impl<T> Ticket<T> {
    fn take(&self) -> Option<FileJob<T>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Run it, and `save` what it changed. Whether it changed anything.
    fn run(&self, on: &mut T, save: impl FnOnce(&mut T) -> Result<(), String>) -> bool {
        let Some(job) = self.take() else {
            return false; // (given up on)
        };
        let r = job(on);
        let changed = r == Ok(true);
        let _ = self.done.send(r.and_then(|c| if c { save(on) } else { Ok(()) }));
        changed
    }
}

/// What the window's thread and the service's threads share.
struct Shared {
    busy: AtomicBool,
    /// Turned off: no more jobs.
    closed: AtomicBool,
    places: Mutex<Places>,
}

struct App {
    shared: Arc<Shared>,
    jobs: Mutex<Sender<Job>>,
    ctx: egui::Context,
    progress: PathBuf,
    reviews: PathBuf,
}

impl App {
    fn send(&self, job: Job) -> Result<(), String> {
        let tx = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        tx.send(job).map_err(|_| "sync was turned off".to_string())?;
        self.ctx.request_repaint();
        Ok(())
    }

    fn wait<T>(&self, job: FileJob<T>, as_job: impl FnOnce(Arc<Ticket<T>>) -> Job) -> Result<(), String> {
        let (done, rx) = channel();
        let t = Arc::new(Ticket {
            job: Mutex::new(Some(job)),
            done,
        });
        self.send(as_job(t.clone()))?;
        let mut waited = Duration::ZERO;
        let step = Duration::from_millis(100);
        loop {
            match rx.recv_timeout(step) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Disconnected) => return Err("quickRS didn't finish the change".into()),
                Err(RecvTimeoutError::Timeout) => waited += step,
            }
            // (taken back, so it can't run any more; one that's running is waited for)
            if (waited >= WAIT || self.shared.closed.load(Ordering::Relaxed)) && t.take().is_some() {
                return Err("quickRS was in the background".into());
            }
        }
    }
}

impl Host for App {
    fn busy(&self) -> bool {
        self.shared.busy.load(Ordering::Relaxed)
    }

    fn places(&self) -> Places {
        self.shared
            .places
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn userdata(&self, job: FileJob<UserData>) -> Result<(), String> {
        self.wait(job, Job::Userdata)
    }

    fn config(&self, job: FileJob<Config>) -> Result<(), String> {
        self.wait(job, Job::Config)
    }

    fn progress(&self, job: FileJob<Map<String, Value>>) -> Result<(), String> {
        if self.shared.closed.load(Ordering::Relaxed) {
            return Err("sync was turned off".into());
        }
        progress::edit_and_wait(&self.progress, job)
    }

    fn reviews(&self) -> BTreeMap<String, Vec<f64>> {
        history::times(&self.reviews)
    }

    fn reviews_beyond(&self, have: &BTreeMap<String, Vec<f64>>) -> Value {
        history::beyond(&self.reviews, have)
    }

    fn add_reviews(&self, runs: &Value) -> Result<(), String> {
        history::add(&self.reviews, runs)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn songs_arrived(&self, count: usize, into: &Path) {
        let _ = self.send(Job::Songs(count, into.to_path_buf()));
    }

    fn wake(&self) {
        self.ctx.request_repaint();
    }

    fn log(&self, line: &str) {
        crate::applog::write(line);
    }
}

struct Running {
    service: Service,
    shared: Arc<Shared>,
    jobs: Receiver<Job>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
    }
}

/// Sync, as `AppState` holds it.
#[derive(Default)]
pub struct Sync {
    running: Option<Running>,
    /// Why it couldn't start ("": it could). It's tried again when its switch is.
    pub error: String,
    /// The library's folders `places` was made from.
    dirs: Vec<PathBuf>,
    /// Frames since its page was last drawn.
    unseen: u32,
    /// What the screenshots show in its place.
    pub staged: Option<Status>,
}

impl Sync {
    pub fn service(&self) -> Option<&Service> {
        self.running.as_ref().map(|r| &r.service)
    }

    pub fn status(&self) -> Status {
        match (&self.staged, &self.running) {
            (Some(s), _) => s.clone(),
            (None, Some(r)) => r.service.status(),
            (None, None) => Status {
                state: State::Off,
                ..Default::default()
            },
        }
    }

    /// Its page is being drawn.
    pub fn seen(&mut self) {
        self.unseen = 0;
    }

    /// Once a frame: with its page closed, no code is left showing and nothing is looked for.
    pub fn frame(&mut self) {
        self.unseen = self.unseen.saturating_add(1);
        if self.unseen == 5
            && let Some(r) = &self.running
        {
            r.service.hide_code();
            r.service.look(false);
        }
    }

    /// The screenshots: the Sync page's `what` ("devices", "code", "enter"), or as it is.
    #[cfg(feature = "shots")]
    pub fn stage(&mut self, what: Option<&str>) {
        use qrs_sync::{find::Found, service::Peer};
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let peer = |name: &str, mins: u64, trouble: &str, near| Peer {
            id: name.into(),
            name: name.into(),
            last: now - mins * 60_000,
            trouble: trouble.into(),
            near,
        };
        let s = Status {
            state: State::Idle,
            name: "Studio PC".into(),
            addresses: vec![std::net::Ipv4Addr::new(192, 168, 1, 20)],
            songs: (214, 1_730_000_000),
            ..Default::default()
        };
        self.staged = what.map(|w| match w {
            "code" => Status {
                code: Some((
                    "407125".into(),
                    std::time::Instant::now() + qrs_sync::service::CODE_FOR,
                )),
                ..s
            },
            "enter" => Status {
                found: vec![Found {
                    id: "a".into(),
                    addr: ([192, 168, 1, 31], 47_653).into(),
                    pairing: Some("Living room laptop".into()),
                }],
                ..s
            },
            _ => Status {
                peers: vec![
                    peer("Galaxy Tab", 3, "", true),
                    peer("Living room laptop", 60 * 26, "", false),
                ],
                gone: 2,
                ..s
            },
        });
    }

    /// Stop it (its switch, a backup put back, the app closing).
    pub fn stop(&mut self) {
        self.running = None;
    }
}

/// The library's folders, for sync: yours are shared; the game's own is left alone, and only looked in so its songs
/// aren't fetched a second time. New songs go in your first folder, or quickRS's own when you have none.
fn places(dirs: &[PathBuf], data: &Path, theirs: impl Fn(&Path) -> bool) -> Places {
    let (others, shared): (Vec<PathBuf>, Vec<PathBuf>) = dirs.iter().cloned().partition(|d| theirs(d));
    let into = shared
        .iter()
        .find(|d| d.is_dir())
        .cloned()
        .unwrap_or_else(|| config::default_songs_dir(data));
    Places { shared, others, into }
}

impl AppState {
    /// Once a frame, and while the window is hidden: sync started or stopped as its switch says, and its jobs run.
    /// `busy`: a song or the amp room is open, so nothing may change under it.
    pub fn sync_step(&mut self, busy: bool) {
        // (not in the screenshots; drive mode, which shares their sound, is the app as it is)
        if !matches!(self.audio_mode, AudioMode::Devices | AudioMode::Silent) && !crate::drive::on() {
            return;
        }
        // (a restored backup, or a settings file that couldn't be read: nothing here may be passed on or saved)
        let on = self.config.bool(ON, false)
            && self.config.unreadable.is_none()
            && self.userdata.unreadable.is_none();
        if !on {
            self.sync.running = None;
            self.sync.error.clear();
            return;
        }
        if self.sync.running.is_none() {
            if self.sync.error.is_empty() {
                self.start_sync(busy);
            }
            return;
        }
        if self.sync.dirs != self.dirs {
            self.sync.dirs = self.dirs.clone();
            let p = places(&self.dirs, &self.data.root, config::is_rs_dlc);
            if let Some(r) = &self.sync.running {
                *r.shared.places.lock().unwrap_or_else(|e| e.into_inner()) = p;
            }
        }
        let jobs: Vec<Job> = match &self.sync.running {
            Some(r) => {
                r.shared.busy.store(busy, Ordering::Relaxed);
                r.jobs.try_iter().collect()
            }
            None => Vec::new(),
        };
        for j in jobs {
            match j {
                Job::Userdata(t) => {
                    let changed = t.run(&mut self.userdata, |u| {
                        u.save();
                        if qrs_library::paths::save_failing(&u.path) {
                            return Err("userdata.json couldn't be saved".into());
                        }
                        Ok(())
                    });
                    self.version += u64::from(changed);
                }
                Job::Config(t) => {
                    let changed = t.run(&mut self.config, |c| {
                        c.save()
                            .map_err(|e| format!("config.json couldn't be saved: {e}"))
                    });
                    if changed {
                        self.show_settings();
                    }
                }
                Job::Songs(n, into) => {
                    self.converted_into(&into);
                    let s = if n == 1 { "" } else { "s" };
                    self.say(format!("{n} song{s} arrived from your other device"));
                }
            }
        }
    }

    /// After one of its switches: what's synced.
    pub fn apply_sync_switches(&mut self) {
        self.sync.error.clear(); // (couldn't start: tried again)
        if let Some(r) = &self.sync.running {
            r.service.set_what(what(&self.config));
        }
    }

    fn start_sync(&mut self, busy: bool) {
        let (tx, jobs) = channel();
        self.sync.dirs = self.dirs.clone();
        let shared = Arc::new(Shared {
            busy: AtomicBool::new(busy),
            closed: AtomicBool::new(false),
            places: Mutex::new(places(&self.dirs, &self.data.root, config::is_rs_dlc)),
        });
        let host = App {
            shared: shared.clone(),
            jobs: Mutex::new(tx),
            ctx: self.ctx.clone(),
            progress: self.data.root.join("progress.json"),
            reviews: self.data.root.join("reviews.json"),
        };
        let dir = self.data.root.join("sync");
        match Service::start(Box::new(host), dir, device_name(), what(&self.config)) {
            Ok(service) => {
                self.sync.running = Some(Running {
                    service,
                    shared,
                    jobs,
                });
            }
            Err(e) => {
                crate::applog::write(&format!("sync: couldn't start: {e}"));
                self.sync.error = e;
            }
        }
    }

    /// The look and the switches that are kept outside config.json put as it says (after another device's settings
    /// came in).
    fn show_settings(&self) {
        let c = &self.config;
        theme::set_theme(ThemeName::parse(&c.str("theme", "midnight")));
        qrs_ui::knobs::set_style(qrs_ui::knobs::KnobStyle::parse(&c.str("knobs", "amp")));
        theme::set_string_colors(c.bool("string_colors", false));
        crate::player::set_from_capo(c.bool("frets_from_capo", true));
        crate::player::hints::set_fingers(c.bool(crate::player::hints::FINGERS_KEY, true));
        self.ctx.request_repaint();
    }
}

/// What the other devices call this one: the computer's name, or the tablet's model.
fn device_name() -> String {
    #[cfg(target_os = "android")]
    let name = crate::android::model();
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(all(unix, not(target_os = "android")))]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            String::from_utf8(out.stdout).ok()
        });
    let name = name.unwrap_or_default();
    // ("fedora.home.arpa": the first part says it)
    let name = name.trim().split('.').next().unwrap_or("").trim();
    if name.is_empty() || name == "localhost" {
        return format!("quickRS on {}", os_name());
    }
    name.chars().take(40).collect()
}

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "a Mac",
        "android" => "Android",
        _ => "Linux",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_folders_are_shared_and_the_games_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("mine");
        let gone = dir.path().join("unplugged");
        let game = dir.path().join("game");
        for d in [&mine, &game] {
            std::fs::create_dir(d).unwrap();
        }
        let is_game = |d: &Path| d.ends_with("game");
        let all = [game.clone(), gone.clone(), mine.clone()];
        let p = places(&all, dir.path(), is_game);
        assert_eq!(p.shared, vec![gone, mine.clone()]);
        assert_eq!(p.others, vec![game.clone()]);
        assert_eq!(p.into, mine, "never the game's folder, nor one that's missing");
        let p = places(&[game], dir.path(), is_game);
        assert_eq!(p.into, config::default_songs_dir(dir.path()));
    }

    #[test]
    fn a_job_runs_once_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Config::load(dir.path().join("config.json"));
        let (done, rx) = channel();
        let t = Ticket {
            job: Mutex::new(Some(Box::new(|c: &mut Config| {
                c.set("theme", "daylight");
                Ok(true)
            }) as FileJob<Config>)),
            done,
        };
        assert!(t.run(&mut c, |c| c.save().map_err(|e| e.to_string())));
        assert_eq!(rx.recv().unwrap(), Ok(()));
        assert!(!t.run(&mut c, |_| panic!("saved twice")));
        assert_eq!(
            Config::load(dir.path().join("config.json")).str("theme", ""),
            "daylight"
        );
    }

    #[test]
    fn this_device_has_a_name() {
        assert!(!device_name().is_empty());
    }
}
