//! The threads that sync: one answers the other devices (and one their question who's there), one asks them, every
//! minute and when told to. Whoever connects drives the whole exchange, both ways, so it's enough that one of the two
//! can reach the other (Android and many firewalls only let connections out).
//!
//! An exchange: what each side has switched on; the scores' and settings' documents, when they differ; the last runs
//! to review; then the songs one side has and the other lacks. Nothing is synced while either side plays a song.
//!
//! The user's files belong to the app's own threads, so they're only touched through `Host`.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use qrs_library::{Config, UserData};
use serde_json::{Map, Value, json};

use crate::doc::{Doc, Track};
use crate::find::{self, Found};
use crate::link::{self, Fault, Key, Link, Partner};
use crate::map;
use crate::songs::{Song, Songs};

/// How often the other devices are looked for.
const EVERY: Duration = Duration::from_secs(60);
/// How long a pairing code shows.
pub const CODE_FOR: Duration = Duration::from_secs(300);
/// Wrong guesses before a code is withdrawn.
const GUESSES: u32 = 5;
/// Connections answered at once.
const AT_ONCE: usize = 6;
/// A song is sent in pieces of this size.
const PIECE: usize = 60_000;

/// What to sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct What {
    pub songs: bool,
    pub scores: bool,
    pub settings: bool,
}

/// The song folders: those shared, the library's others (the game's own), and where new songs go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places {
    pub shared: Vec<PathBuf>,
    pub others: Vec<PathBuf>,
    pub into: PathBuf,
}

/// The files merged entry by entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Userdata,
    Progress,
    Config,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Userdata => "userdata",
            Part::Progress => "progress",
            Part::Config => "config",
        }
    }

    fn parse(s: &str) -> Option<Part> {
        [Part::Userdata, Part::Progress, Part::Config]
            .into_iter()
            .find(|p| p.name() == s)
    }

    fn on(self, w: What) -> bool {
        match self {
            Part::Config => w.settings,
            _ => w.scores,
        }
    }
}

/// A job on one of the user's files; what it returns: whether it changed the file's contents, or why it couldn't.
pub type FileJob<T> = Box<dyn FnOnce(&mut T) -> Result<bool, String> + Send>;

/// The app, as sync sees it. The calls come from sync's threads and wait until the job is done.
pub trait Host: Send + Sync + 'static {
    /// A song (or the amp room) is open: sync waits.
    fn busy(&self) -> bool;
    fn places(&self) -> Places;
    /// Run a job on the user data, on the thread that owns it; saved (and shown) when it changed.
    fn userdata(&self, job: FileJob<UserData>) -> Result<(), String>;
    fn config(&self, job: FileJob<Config>) -> Result<(), String>;
    /// ...on progress.json's contents.
    fn progress(&self, job: FileJob<Map<String, Value>>) -> Result<(), String>;
    /// The saved runs to review: song part -> when each was played.
    fn reviews(&self) -> BTreeMap<String, Vec<f64>>;
    /// Those runs that `have` lacks, as reviews.json holds them.
    fn reviews_beyond(&self, have: &BTreeMap<String, Vec<f64>>) -> Value;
    fn add_reviews(&self, runs: &Value) -> Result<(), String>;
    /// Songs arrived in this folder.
    fn songs_arrived(&self, count: usize, into: &std::path::Path);
    /// `Status` changed.
    fn wake(&self);
    fn log(&self, line: &str);
}

/// A paired device, as shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    /// When it last synced whole (ms since 1970; 0: not yet).
    pub last: u64,
    /// What went wrong the last time ("": nothing).
    pub trouble: String,
    /// It answered the last time it was looked for.
    pub near: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    /// Not running.
    #[default]
    Off,
    Idle,
    Looking,
    /// With this device: what's being done.
    Syncing {
        with: String,
        doing: String,
    },
}

/// A song on its way: its name, and how many of how many.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moving {
    pub name: String,
    pub done: usize,
    pub of: usize,
    pub sending: bool,
}

/// What the app shows.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub state: State,
    pub peers: Vec<Peer>,
    /// The pairing code shown here, and until when.
    pub code: Option<(String, Instant)>,
    /// Devices showing a code, found while entering one.
    pub found: Vec<Found>,
    /// A pairing under way, or how the last one went (true: paired).
    pub pairing: bool,
    pub paired: Option<(bool, String)>,
    pub moving: Option<Moving>,
    /// Songs shared from here, their size, and those deleted here that aren't fetched again.
    pub songs: (usize, u64),
    pub gone: usize,
    /// Why this device can't be found by the others ("": it can).
    pub deaf: String,
    /// This device's name and addresses.
    pub name: String,
    pub addresses: Vec<Ipv4Addr>,
}

struct Saved {
    id: String,
    /// 1 on the device that showed the first code: its settings stand at the first sync.
    first: u64,
    peers: Vec<SavedPeer>,
}

#[derive(Clone)]
struct SavedPeer {
    id: String,
    name: String,
    key: Key,
    addr: Option<SocketAddr>,
    last: u64,
}

enum Ask {
    Now,
    Pair {
        to: SocketAddr,
        code: String,
    },
    PairAt {
        addr: Ipv4Addr,
        code: String,
    },
    /// `looking` changed.
    Look,
    ForgetGone,
}

struct Core {
    host: Box<dyn Host>,
    dir: PathBuf,
    port: u16,
    name: String,
    what: Mutex<What>,
    status: Mutex<Status>,
    saved: Mutex<Saved>,
    songs: Mutex<Songs>,
    /// One look through the folders, or one change to the files, at a time.
    tracks: Mutex<()>,
    stop: AtomicBool,
    looking: AtomicBool,
    tcp_port: Mutex<u16>,
    guesses: Mutex<u32>,
    /// One pairing at a time, so guesses can't be made side by side.
    pairing: Mutex<()>,
    answering: AtomicUsize,
}

/// Sync, running until dropped.
pub struct Service {
    core: Arc<Core>,
    tx: Sender<Ask>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// -- what's kept (`<data>/sync/devices.json`) -----------------------------------------------------------------------

fn devices_file(dir: &std::path::Path) -> PathBuf {
    dir.join("devices.json")
}

fn load(dir: &std::path::Path) -> Result<Saved, String> {
    use qrs_library::paths::{JsonFile, read_json_file};
    let m = match read_json_file(&devices_file(dir)) {
        JsonFile::Object(m) => m,
        JsonFile::Unreadable(e) => return Err(format!("devices.json couldn't be read: {e}")),
        JsonFile::Missing | JsonFile::Bad => Map::new(),
    };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let v = Value::Object(m);
    let id = Some(text(&v, "id"))
        .filter(|i| crate::unhex::<16>(i).is_some())
        .unwrap_or_else(|| crate::hex(&crate::random::<16>()));
    let peers = v
        .get("peers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(SavedPeer {
                id: text(p, "id"),
                name: text(p, "name"),
                key: crate::unhex(&text(p, "key"))?,
                addr: text(p, "addr").parse().ok(),
                last: p.get("last").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect();
    Ok(Saved {
        id,
        first: v.get("first").and_then(Value::as_u64).unwrap_or(0),
        peers,
    })
}

fn save(dir: &std::path::Path, s: &Saved) -> Result<(), String> {
    let peers: Vec<Value> = s
        .peers
        .iter()
        .map(|p| {
            json!({"id": p.id, "name": p.name, "key": crate::hex(&p.key), "last": p.last,
                "addr": p.addr.map(|a| a.to_string())})
        })
        .collect();
    let path = devices_file(dir);
    let v = json!({"id": s.id, "first": s.first, "peers": peers});
    // (the keys to the other devices: for this user's eyes only. The folder is closed first, so the file is never
    // open to others, not even while it's written)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    qrs_library::paths::write_atomic(&path, &v.to_string()).map_err(|e| e.to_string())
}

// -- the service ------------------------------------------------------------------------------------------------------

impl Service {
    /// Start syncing: `dir` is where sync keeps its own files (`<data>/sync`), `name` this device's name.
    pub fn start(host: Box<dyn Host>, dir: PathBuf, name: String, what: What) -> Result<Service, String> {
        let port = std::env::var("QUICKRS_SYNC_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(find::PORT);
        Self::start_on(host, dir, name, what, port, Ipv4Addr::UNSPECIFIED)
    }

    pub fn start_on(
        host: Box<dyn Host>,
        dir: PathBuf,
        name: String,
        what: What,
        port: u16,
        on: Ipv4Addr,
    ) -> Result<Service, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let saved = load(&dir)?;
        save(&dir, &saved)?;
        let mut deaf = String::new();
        // (another quickRS has the port, say another user's: any port does, the answer to "who's there" names it)
        let tcp = TcpListener::bind((on, port)).or_else(|_| TcpListener::bind((on, 0)));
        let udp = UdpSocket::bind((on, port));
        if let Err(e) = tcp.as_ref().map(|_| ()).and(udp.as_ref().map(|_| ())) {
            deaf = format!("the other devices can't find this one (port {port}: {e})");
            host.log(&format!("sync: {deaf}"));
        }
        let core = Arc::new(Core {
            songs: Mutex::new(Songs::load(dir.join("songs.json"))),
            status: Mutex::new(Status {
                state: State::Idle,
                deaf,
                name: name.clone(),
                addresses: find::addresses(),
                ..Default::default()
            }),
            host,
            dir,
            port,
            name,
            what: Mutex::new(what),
            saved: Mutex::new(saved),
            tracks: Mutex::new(()),
            stop: AtomicBool::new(false),
            looking: AtomicBool::new(false),
            tcp_port: Mutex::new(0),
            guesses: Mutex::new(0),
            pairing: Mutex::new(()),
            answering: AtomicUsize::new(0),
        });
        core.show_peers();
        let (tx, rx) = channel();
        let mut threads = Vec::new();
        let mut spawn = |name: &str, f: Box<dyn FnOnce(Arc<Core>) + Send>| {
            let c = core.clone();
            let t = std::thread::Builder::new()
                .name(name.into())
                .spawn(move || f(c))
                .map_err(|e| e.to_string())?;
            threads.push(t);
            Ok::<(), String>(())
        };
        if let Ok(l) = tcp {
            *lock(&core.tcp_port) = l.local_addr().map_or(port, |a| a.port());
            spawn("sync-listen", Box::new(move |c| c.listen(l)))?;
        }
        if let Ok(u) = udp {
            spawn("sync-answer", Box::new(move |c| c.answer_questions(u)))?;
        }
        spawn("sync", Box::new(move |c| c.run(rx)))?;
        Ok(Service { core, tx, threads })
    }

    pub fn status(&self) -> Status {
        lock(&self.core.status).clone()
    }

    pub fn set_what(&self, w: What) {
        *lock(&self.core.what) = w;
    }

    pub fn sync_now(&self) {
        let _ = self.tx.send(Ask::Now);
    }

    /// Show a pairing code (a new one each time).
    pub fn show_code(&self) {
        let n = u32::from_le_bytes(crate::random()) % 1_000_000;
        *lock(&self.core.guesses) = 0;
        self.core.with(|s| {
            s.code = Some((format!("{n:06}"), Instant::now() + CODE_FOR));
            s.paired = None;
            s.addresses = find::addresses();
        });
    }

    pub fn hide_code(&self) {
        self.core.with(|s| s.code = None);
    }

    /// Look for devices showing a code (`Status::found`), until told not to.
    pub fn look(&self, on: bool) {
        self.core.looking.store(on, Ordering::Relaxed);
        self.core.with(|s| {
            s.found.clear();
            if on {
                s.paired = None;
            }
        });
        let _ = self.tx.send(Ask::Look);
    }

    /// Carry on looking after a pairing that failed (what went wrong stays in `Status::paired`).
    pub fn look_again(&self) {
        self.core.looking.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Ask::Look);
    }

    pub fn pair(&self, to: SocketAddr, code: &str) {
        self.pairing_starts();
        let _ = self.tx.send(Ask::Pair {
            to,
            code: code.into(),
        });
    }

    /// Pair with the device at this address, when it wasn't found by itself.
    pub fn pair_at(&self, addr: Ipv4Addr, code: &str) {
        self.pairing_starts();
        let _ = self.tx.send(Ask::PairAt {
            addr,
            code: code.into(),
        });
    }

    fn pairing_starts(&self) {
        self.core.looking.store(false, Ordering::Relaxed);
        self.core.with(|s| {
            s.pairing = true;
            s.paired = None;
        });
    }

    /// Stop syncing with a device (it finds out when it next asks). What it already has stays there.
    pub fn unpair(&self, id: &str) {
        self.core.change(|s| s.peers.retain(|p| p.id != id));
        self.core.show_peers();
    }

    /// Fetch the songs deleted here again.
    pub fn forget_gone(&self) {
        let _ = self.tx.send(Ask::ForgetGone);
    }

    /// Tests: where this one listens.
    pub fn address(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, *lock(&self.core.tcp_port)))
    }
}

impl Drop for Service {
    /// Told to stop, without waiting for a connection that's under way (it stops at its next step).
    fn drop(&mut self) {
        self.core.stop.store(true, Ordering::Relaxed);
        self.core.looking.store(false, Ordering::Relaxed);
        // (the two that listen are woken by a call from here, and waited for: their port is free after)
        let _ = TcpStream::connect_timeout(&self.address(), Duration::from_millis(300));
        if let Ok(u) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
            let _ = u.send_to(b"", (Ipv4Addr::LOCALHOST, self.core.port));
        }
        let _ = self.tx.send(Ask::Look);
        for t in self.threads.drain(..) {
            if t.thread().name() != Some("sync") {
                let _ = t.join();
            }
        }
    }
}

/// Says `wait` to the other side every few seconds while something here takes its time.
fn keep_waiting<T: Send>(l: &mut Link, work: impl FnOnce() -> T + Send) -> Result<T, Fault> {
    let done = (Mutex::new(None), Condvar::new());
    std::thread::scope(|s| {
        s.spawn(|| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            *lock(&done.0) = Some(r);
            done.1.notify_all();
        });
        let mut got = lock(&done.0);
        let mut lost = None;
        loop {
            if let Some(r) = got.take() {
                return match lost {
                    Some(e) => Err(e),
                    None => r.map_err(|_| Fault::Other("something went wrong here".into())),
                };
            }
            let (g, late) = done
                .1
                .wait_timeout(got, Duration::from_secs(5))
                .unwrap_or_else(|e| e.into_inner());
            got = g;
            if late.timed_out() && lost.is_none() {
                lost = l.send(&json!({"wait": true})).err();
            }
        }
    })
}

fn said(e: String) -> Fault {
    Fault::Other(e)
}

impl Core {
    fn with(&self, f: impl FnOnce(&mut Status)) {
        f(&mut lock(&self.status));
        self.host.wake();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Change what's kept, and keep it.
    fn change(&self, f: impl FnOnce(&mut Saved)) {
        let mut s = lock(&self.saved);
        f(&mut s);
        if let Err(e) = save(&self.dir, &s) {
            self.host
                .log(&format!("sync: couldn't save the paired devices: {e}"));
        }
    }

    /// The paired devices, as kept, into the status.
    fn show_peers(&self) {
        let peers = lock(&self.saved).peers.clone();
        self.with(|s| {
            s.peers = peers
                .into_iter()
                .map(|p| {
                    let was = s.peers.iter().find(|x| x.id == p.id).cloned().unwrap_or_default();
                    Peer {
                        id: p.id,
                        name: p.name,
                        last: p.last,
                        ..was
                    }
                })
                .collect();
        });
    }

    fn peer(&self, id: &str, f: impl FnOnce(&mut Peer)) {
        self.with(|s| {
            if let Some(p) = s.peers.iter_mut().find(|p| p.id == id) {
                f(p);
            }
        });
    }

    fn doing(&self, with: &str, doing: &str) {
        self.with(|s| {
            s.state = State::Syncing {
                with: with.into(),
                doing: doing.into(),
            };
        });
    }

    // -- answering ----------------------------------------------------------------------------------------------------

    fn listen(self: Arc<Self>, l: TcpListener) {
        for c in l.incoming() {
            if self.stopped() {
                return;
            }
            let Ok(c) = c else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            if self.answering.fetch_add(1, Ordering::Relaxed) >= AT_ONCE {
                self.answering.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let me = self.clone();
            let t = std::thread::Builder::new()
                .name("sync-serve".into())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.serve(c)));
                    me.answering.fetch_sub(1, Ordering::Relaxed);
                });
            if t.is_err() {
                self.answering.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }

    fn answer_questions(self: Arc<Self>, u: UdpSocket) {
        let mut buf = [0u8; 1024];
        loop {
            let got = u.recv_from(&mut buf);
            if self.stopped() {
                return;
            }
            let Ok((n, from)) = got else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let id = lock(&self.saved).id.clone();
            let pairing = self.code().map(|_| self.name.clone());
            let port = *lock(&self.tcp_port);
            if let Some(r) = find::reply(&buf[..n], &id, port, pairing.as_deref()) {
                let _ = u.send_to(r.as_bytes(), from);
            }
        }
    }

    /// The code showing, if there is one still good.
    fn code(&self) -> Option<String> {
        let s = lock(&self.status);
        s.code
            .as_ref()
            .filter(|(_, until)| Instant::now() < *until)
            .map(|(c, _)| c.clone())
    }

    fn serve(&self, tcp: TcpStream) {
        match link::greet(tcp) {
            Err(_) => {}
            Ok(link::Incoming::Pairing(tcp)) => self.serve_pairing(tcp),
            Ok(link::Incoming::Known(tcp, id)) => {
                let known = lock(&self.saved).peers.iter().find(|p| p.id == id).cloned();
                let Ok(mut l) = link::answer(tcp, &id, known.as_ref().map(|p| &p.key)) else {
                    return;
                };
                let Some(p) = known else { return };
                let r = self.serve_sync(&mut l, &p);
                self.ended(&p, r);
            }
        }
    }

    fn serve_pairing(&self, tcp: TcpStream) {
        let _one = lock(&self.pairing);
        let Some(code) = self.code() else {
            return link::refuse(tcp);
        };
        // (counted before it's tried, so a guess that's broken off counts too)
        let n = {
            let mut g = lock(&self.guesses);
            *g += 1;
            *g
        };
        let id = lock(&self.saved).id.clone();
        match link::answer_pair(tcp, &code, &id, &self.name) {
            Ok(p) => {
                self.with(|s| {
                    s.code = None;
                    s.paired = Some((true, p.name.clone()));
                });
                self.add_peer(p, None, 1);
            }
            Err(e) => {
                self.host.log(&format!("sync: a pairing failed: {e}"));
                if n >= GUESSES {
                    self.with(|s| {
                        s.code = None;
                        s.paired = Some((false, "too many wrong codes: show a new one".into()));
                    });
                }
            }
        }
    }

    fn add_peer(&self, p: Partner, addr: Option<SocketAddr>, first: u64) {
        self.host.log(&format!("sync: paired with {}", p.name));
        self.change(|s| {
            if s.peers.is_empty() {
                s.first = first;
            }
            s.peers.retain(|x| x.id != p.id);
            s.peers.push(SavedPeer {
                id: p.id,
                name: p.name,
                key: p.key,
                addr,
                last: 0,
            });
        });
        self.show_peers();
    }

    /// An exchange with `p` ended.
    fn ended(&self, p: &SavedPeer, r: Result<bool, Fault>) {
        match r {
            Ok(whole) => {
                if whole {
                    let now = crate::now_ms();
                    self.change(|s| {
                        if let Some(x) = s.peers.iter_mut().find(|x| x.id == p.id) {
                            x.last = now;
                        }
                    });
                    self.show_peers();
                }
                self.peer(&p.id, |x| {
                    x.near = true;
                    x.trouble.clear();
                });
            }
            Err(e) => {
                self.host.log(&format!("sync: with {}: {e}", p.name));
                self.peer(&p.id, |x| x.trouble = e.to_string());
            }
        }
        self.with(|s| {
            s.state = State::Idle;
            s.moving = None;
        });
    }

    // -- the files ----------------------------------------------------------------------------------------------------

    /// Bring a file's document up to date, with another device's taken in; what it holds then.
    fn reconcile(&self, part: Part, remote: Option<Doc>) -> Result<Doc, Fault> {
        let _one = lock(&self.tracks);
        let (me, first) = {
            let s = lock(&self.saved);
            (s.id.clone(), s.first)
        };
        let file = self.dir.join(format!("{}.json", part.name()));
        let track = Track::load(&file).map_err(said)?;
        let (tx, rx) = channel();
        // (what the file holds is read, merged and written in one go, on the thread that owns it)
        let merge = move |local: crate::doc::Flat, mark: Option<u64>| {
            let mut track = track;
            let before = track.doc.clone();
            let out = track.reconcile(&local, mark, remote.as_ref(), &me, first, crate::now_ms());
            if out.is_some() || track.doc != before {
                track.save(&file)?;
            }
            let _ = tx.send(track.doc);
            Ok::<_, String>(out)
        };
        match part {
            Part::Userdata => self.host.userdata(Box::new(move |u| {
                if let Some(e) = &u.unreadable {
                    return Err(format!("the scores couldn't be read: {e}"));
                }
                Ok(match merge(map::from_userdata(u), map::userdata_mark(u))? {
                    Some((flat, mark)) => {
                        map::into_userdata(&flat, mark, u);
                        true
                    }
                    None => false,
                })
            })),
            Part::Config => self.host.config(Box::new(move |c| {
                if let Some(e) = &c.unreadable {
                    return Err(format!("the settings couldn't be read: {e}"));
                }
                Ok(match merge(map::from_config(c), map::config_mark(c))? {
                    Some((flat, mark)) => {
                        map::into_config(&flat, mark, c);
                        true
                    }
                    None => false,
                })
            })),
            Part::Progress => self.host.progress(Box::new(move |m| {
                Ok(match merge(map::from_progress(m), map::progress_mark(m))? {
                    Some((flat, mark)) => {
                        map::into_progress(&flat, mark, m);
                        true
                    }
                    None => false,
                })
            })),
        }
        .map_err(said)?;
        rx.try_recv()
            .map_err(|_| said("the file couldn't be read".into()))
    }

    /// A document that came from another device.
    fn theirs(part: Part, v: &Value) -> Doc {
        let mut d = Doc::from_json(v.get("doc").unwrap_or(&Value::Null));
        if part == Part::Config {
            map::only_settings(&mut d);
        }
        d
    }

    /// Look through the song folders again; the songs here.
    fn list_songs(&self) -> Vec<Song> {
        let places = self.host.places();
        let mut s = lock(&self.songs);
        s.refresh(&places.shared, &places.others, &|| !self.stopped());
        let list = s.list();
        let gone = s.gone();
        drop(s);
        self.with(|st| {
            st.songs = (list.len(), list.iter().map(|x| x.size).sum());
            st.gone = gone;
        });
        list
    }

    // -- an exchange, the side that answers ---------------------------------------------------------------------------

    /// Returns whether it went through to the end.
    fn serve_sync(&self, l: &mut Link, p: &SavedPeer) -> Result<bool, Fault> {
        let hello = l.json()?;
        let mine = *lock(&self.what);
        let busy = self.host.busy();
        l.send(&json!({"hello": 1, "what": what_json(mine), "busy": busy}))?;
        if busy || hello.get("busy") == Some(&json!(true)) {
            return Ok(false);
        }
        let mut into: Option<(PathBuf, usize)> = None;
        let r = self.serve_asks(l, p, mine, &mut into);
        if let Some((dir, n)) = into {
            self.host.songs_arrived(n, &dir);
        }
        r
    }

    fn serve_asks(
        &self,
        l: &mut Link,
        p: &SavedPeer,
        mine: What,
        into: &mut Option<(PathBuf, usize)>,
    ) -> Result<bool, Fault> {
        let mut wanted: Vec<Song> = Vec::new();
        loop {
            let v = l.json()?;
            if self.stopped() {
                let _ = l.send(&json!({"error": "sync was turned off there"}));
                return Ok(false);
            }
            let op = v.get("op").and_then(Value::as_str).unwrap_or("");
            let allowed = match op {
                "doc" | "put_doc" => part_of(&v).is_some_and(|x| x.on(mine)),
                "reviews" | "put_reviews" => mine.scores,
                "songs" | "get" | "offer" | "put" => mine.songs,
                "bye" => return Ok(true),
                _ => false,
            };
            if !allowed {
                l.send(&json!({"error": "that isn't synced here"}))?;
                continue;
            }
            // (a job here that fails is told, and ends the exchange)
            let answer = self.answer_op(l, p, op, &v, &mut wanted, into);
            match answer {
                Ok(Some(a)) => l.send(&a)?,
                Ok(None) => {}
                Err(e) => {
                    let _ = l.send(&json!({"error": e.to_string()}));
                    return Err(e);
                }
            }
        }
    }

    fn answer_op(
        &self,
        l: &mut Link,
        p: &SavedPeer,
        op: &str,
        v: &Value,
        wanted: &mut Vec<Song>,
        into: &mut Option<(PathBuf, usize)>,
    ) -> Result<Option<Value>, Fault> {
        Ok(Some(match op {
            "doc" => {
                let part = part_of(v).ok_or_else(|| said("an unknown file".into()))?;
                self.doing(&p.name, doing_part(part));
                let doc = self.reconcile(part, None)?;
                json!({"same": v.get("digest") == Some(&json!(doc.digest()))})
            }
            "put_doc" => {
                let part = part_of(v).ok_or_else(|| said("an unknown file".into()))?;
                let doc = self.reconcile(part, Some(Self::theirs(part, v)))?;
                json!({"doc": doc.to_json()})
            }
            "reviews" => {
                let have = times(v);
                json!({"runs": self.host.reviews_beyond(&have), "have": self.host.reviews()})
            }
            "put_reviews" => {
                self.host
                    .add_reviews(v.get("runs").unwrap_or(&Value::Null))
                    .map_err(said)?;
                json!({"ok": true})
            }
            "songs" => {
                self.doing(&p.name, "looking through the songs");
                let list = keep_waiting(l, || self.list_songs())?;
                json!({"songs": list})
            }
            "get" => {
                let hash = v.get("hash").and_then(Value::as_str).unwrap_or("");
                self.doing(&p.name, "sending songs");
                self.with(|s| s.moving = moving(v, true));
                return self.send_song(l, hash).map(|_| None);
            }
            "offer" => {
                *wanted = lock(&self.songs).wanted(&songs_in(v));
                json!({"want": wanted.iter().map(|s| &s.hash).collect::<Vec<_>>()})
            }
            "put" => {
                let song: Song = serde_json::from_value(v.get("song").cloned().unwrap_or_default())
                    .ok()
                    .filter(|s| wanted.contains(s))
                    .ok_or_else(|| said("a song that wasn't asked for".into()))?;
                self.doing(&p.name, "receiving songs");
                self.with(|s| s.moving = moving(v, false));
                let dir = self.receive_song(l, &song)?;
                into.get_or_insert((dir, 0)).1 += 1;
                json!({"ok": true})
            }
            _ => json!({"error": "an unknown question"}),
        }))
    }

    /// Send a song's bytes (or that it's gone).
    fn send_song(&self, l: &mut Link, hash: &str) -> Result<bool, Fault> {
        let found = lock(&self.songs).path_of(hash);
        let file = found.and_then(|(s, p)| Some((s, std::fs::File::open(p).ok()?)));
        let Some((song, mut f)) = file else {
            l.send(&json!({"gone": true}))?;
            return Ok(false);
        };
        l.send(&json!({"size": song.size}))?;
        let mut buf = vec![0u8; PIECE];
        let mut left = song.size;
        while left > 0 {
            let n = f.read(&mut buf)?;
            if n == 0 || self.stopped() {
                return Err(said(format!("{} couldn't be sent whole", song.name)));
            }
            let n = n.min(left as usize);
            l.send_bytes(&buf[..n])?;
            left -= n as u64;
        }
        Ok(true)
    }

    /// Take a song's bytes and put it in place; the folder new songs go in.
    fn receive_song(&self, l: &mut Link, song: &Song) -> Result<PathBuf, Fault> {
        let into = self.host.places().into;
        let mut inc = lock(&self.songs).receive(song, &into).map_err(said)?;
        while !inc.whole() {
            if self.stopped() {
                return Err(said("sync was turned off".into()));
            }
            inc.write(&l.bytes()?).map_err(said)?;
        }
        let path = inc.finish(&self.dir.join("replaced")).map_err(said)?;
        lock(&self.songs).received(song, &path);
        // (counted properly at the next look through the folders)
        self.with(|s| s.songs = (s.songs.0 + 1, s.songs.1 + song.size));
        self.host.log(&format!("sync: received {}", path.display()));
        Ok(into)
    }

    // -- an exchange, the side that asks ------------------------------------------------------------------------------

    fn sync_with(&self, l: &mut Link, p: &SavedPeer) -> Result<bool, Fault> {
        let mine = *lock(&self.what);
        let busy = self.host.busy();
        self.doing(&p.name, "comparing");
        let v = l.ask(&json!({"hello": 1, "busy": busy}))?;
        if busy || v.get("busy") == Some(&json!(true)) {
            return Ok(false);
        }
        let on = |k: &str| v.get("what").and_then(|w| w.get(k)) == Some(&json!(true));
        let both = What {
            songs: mine.songs && on("songs"),
            scores: mine.scores && on("scores"),
            settings: mine.settings && on("settings"),
        };
        for part in [Part::Userdata, Part::Progress, Part::Config] {
            if !part.on(both) || self.stopped() {
                continue;
            }
            self.doing(&p.name, doing_part(part));
            let doc = self.reconcile(part, None)?;
            let v = l.ask(&json!({"op": "doc", "part": part.name(), "digest": doc.digest()}))?;
            if v.get("same") != Some(&json!(true)) {
                let v = l.ask(&json!({"op": "put_doc", "part": part.name(), "doc": doc.to_json()}))?;
                self.reconcile(part, Some(Self::theirs(part, &v)))?;
            }
        }
        if both.scores && !self.stopped() {
            let v = l.ask(&json!({"op": "reviews", "have": self.host.reviews()}))?;
            let theirs = times(&v);
            self.host
                .add_reviews(v.get("runs").unwrap_or(&Value::Null))
                .map_err(said)?;
            let runs = self.host.reviews_beyond(&theirs);
            if runs.as_object().is_some_and(|m| !m.is_empty()) {
                l.ask(&json!({"op": "put_reviews", "runs": runs}))?;
            }
        }
        if both.songs && !self.stopped() {
            let mut into = None;
            let r = self.sync_songs(l, p, &mut into);
            if let Some((dir, n)) = into {
                self.host.songs_arrived(n, &dir);
            }
            r?;
        }
        if self.stopped() {
            return Ok(false);
        }
        l.send(&json!({"op": "bye"}))?;
        Ok(true)
    }

    fn sync_songs(
        &self,
        l: &mut Link,
        p: &SavedPeer,
        into: &mut Option<(PathBuf, usize)>,
    ) -> Result<(), Fault> {
        self.doing(&p.name, "looking through the songs");
        // (their list, and mine made meanwhile)
        l.send(&json!({"op": "songs"}))?;
        let mine = self.list_songs();
        let theirs = songs_in(&l.json()?);
        let want = lock(&self.songs).wanted(&theirs);
        for (i, song) in want.iter().enumerate() {
            if self.stopped() {
                return Ok(());
            }
            self.doing(&p.name, "receiving songs");
            let m = json!({"name": song.name, "done": i, "of": want.len()});
            self.with(|s| s.moving = moving(&m, false));
            let v = l.ask(
                &json!({"op": "get", "hash": song.hash, "name": song.name, "done": i, "of": want.len()}),
            )?;
            if v.get("size").and_then(Value::as_u64) != Some(song.size) {
                continue; // (it went, or changed, since)
            }
            let dir = self.receive_song(l, song)?;
            into.get_or_insert((dir, 0)).1 += 1;
        }
        if mine.is_empty() {
            return Ok(());
        }
        let v = l.ask(&json!({"op": "offer", "songs": mine}))?;
        let hashes: Vec<&str> = v
            .get("want")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let give: Vec<&Song> = mine
            .iter()
            .filter(|s| hashes.contains(&s.hash.as_str()))
            .collect();
        for (i, song) in give.iter().enumerate() {
            if self.stopped() {
                return Ok(());
            }
            self.doing(&p.name, "sending songs");
            let m = json!({"op": "put", "song": song, "name": song.name, "done": i, "of": give.len()});
            self.with(|s| s.moving = moving(&m, true));
            // (gone since the look: not offered to be sent)
            if !lock(&self.songs)
                .path_of(&song.hash)
                .is_some_and(|(_, p)| p.is_file())
            {
                continue;
            }
            l.send(&m)?;
            self.push_song(l, song)?;
            l.json()?;
        }
        Ok(())
    }

    /// A song's bytes after `put`.
    fn push_song(&self, l: &mut Link, song: &Song) -> Result<(), Fault> {
        let (_, path) = lock(&self.songs)
            .path_of(&song.hash)
            .ok_or_else(|| said(format!("{} is gone", song.name)))?;
        let mut f = std::fs::File::open(path)?;
        let mut buf = vec![0u8; PIECE];
        let mut left = song.size;
        while left > 0 {
            let n = f.read(&mut buf)?.min(left as usize);
            if n == 0 || self.stopped() {
                return Err(said(format!("{} couldn't be sent whole", song.name)));
            }
            l.send_bytes(&buf[..n])?;
            left -= n as u64;
        }
        Ok(())
    }

    // -- the thread that asks -----------------------------------------------------------------------------------------

    fn run(self: Arc<Self>, rx: Receiver<Ask>) {
        // (the first look a few seconds after the start, so it's not in the start's way)
        let mut next = Instant::now() + Duration::from_secs(4);
        loop {
            let wait = if self.looking.load(Ordering::Relaxed) {
                Duration::ZERO
            } else {
                next.saturating_duration_since(Instant::now())
            };
            let ask = match rx.recv_timeout(wait) {
                Ok(a) => Some(a),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if self.stopped() {
                return;
            }
            match ask {
                Some(Ask::Look) => continue,
                Some(Ask::Pair { to, code }) => self.pair_with(Some(to), &code),
                Some(Ask::PairAt { addr, code }) => {
                    let id = lock(&self.saved).id.clone();
                    let f = find::ask(&id, self.port, Some(addr), Duration::from_secs(2), &|f| {
                        !f.is_empty()
                    });
                    // (nothing answers there: its usual port is tried all the same)
                    let to = f.first().map_or(SocketAddr::from((addr, self.port)), |f| f.addr);
                    self.pair_with(Some(to), &code)
                }
                Some(Ask::ForgetGone) => lock(&self.songs).forget_gone(),
                Some(Ask::Now) => {}
                None if self.looking.load(Ordering::Relaxed) => {
                    self.look_for_codes();
                    continue;
                }
                None => {}
            }
            self.sync_all();
            // (a little more or less than a minute, so two devices don't keep calling at the same moment)
            next = Instant::now()
                + EVERY
                + Duration::from_millis(u16::from_le_bytes(crate::random()) as u64 / 8);
        }
    }

    fn look_for_codes(&self) {
        let id = lock(&self.saved).id.clone();
        let found: Vec<Found> = find::ask(&id, self.port, None, Duration::from_secs(2), &|_| {
            !self.looking.load(Ordering::Relaxed)
        })
        .into_iter()
        .filter(|f| f.pairing.is_some())
        .collect();
        if self.looking.load(Ordering::Relaxed) && lock(&self.status).found != found {
            self.with(|s| s.found = found);
        }
    }

    fn pair_with(&self, to: Option<SocketAddr>, code: &str) {
        let id = lock(&self.saved).id.clone();
        let r = to
            .ok_or_else(|| said("no device to pair with".into()))
            .and_then(|a| Ok((a, TcpStream::connect_timeout(&a, Duration::from_secs(4))?)))
            .and_then(|(a, tcp)| Ok((a, link::pair(tcp, code, &id, &self.name)?)));
        let paired = match r {
            Ok((a, p)) => {
                let name = p.name.clone();
                self.add_peer(p, Some(a), 0);
                (true, name)
            }
            Err(e) => {
                self.host.log(&format!("sync: pairing failed: {e}"));
                (false, e.to_string())
            }
        };
        self.with(|s| {
            s.pairing = false;
            s.found.clear();
            s.paired = Some(paired);
        });
    }

    fn sync_all(&self) {
        let (id, peers) = {
            let s = lock(&self.saved);
            (s.id.clone(), s.peers.clone())
        };
        if peers.is_empty() {
            return;
        }
        if *lock(&self.what) == What::default() || self.host.busy() {
            return;
        }
        self.with(|s| {
            s.addresses = find::addresses();
            if s.state == State::Idle {
                s.state = State::Looking;
            }
        });
        let found = find::ask(&id, self.port, None, Duration::from_millis(2500), &|f| {
            self.stopped() || peers.iter().all(|p| f.iter().any(|x| x.id == p.id))
        });
        for p in &peers {
            if self.stopped() {
                return;
            }
            // where it answered from, else where it last was (a network that drops broadcasts)
            let addr = found.iter().find(|f| f.id == p.id).map(|f| f.addr).or(p.addr);
            let tcp =
                addr.and_then(|a| Some((a, TcpStream::connect_timeout(&a, Duration::from_secs(3)).ok()?)));
            let Some((a, tcp)) = tcp else {
                self.peer(&p.id, |x| {
                    x.near = false;
                    x.trouble.clear();
                });
                continue;
            };
            if p.addr != Some(a) {
                self.change(|s| {
                    if let Some(x) = s.peers.iter_mut().find(|x| x.id == p.id) {
                        x.addr = Some(a);
                    }
                });
            }
            let r = link::open(tcp, &id, &p.key).and_then(|mut l| self.sync_with(&mut l, p));
            self.ended(p, r);
        }
        self.with(|s| {
            if s.state == State::Looking {
                s.state = State::Idle;
            }
        });
    }
}

fn what_json(w: What) -> Value {
    json!({"songs": w.songs, "scores": w.scores, "settings": w.settings})
}

fn part_of(v: &Value) -> Option<Part> {
    Part::parse(v.get("part")?.as_str()?)
}

fn doing_part(p: Part) -> &'static str {
    match p {
        Part::Config => "settings",
        _ => "scores",
    }
}

fn times(v: &Value) -> BTreeMap<String, Vec<f64>> {
    serde_json::from_value(v.get("have").cloned().unwrap_or_default()).unwrap_or_default()
}

fn songs_in(v: &Value) -> Vec<Song> {
    serde_json::from_value(v.get("songs").cloned().unwrap_or_default()).unwrap_or_default()
}

fn moving(v: &Value, sending: bool) -> Option<Moving> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
    Some(Moving {
        name: v
            .get("name")?
            .as_str()?
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect(),
        done: n("done"),
        of: n("of"),
        sending,
    })
}
