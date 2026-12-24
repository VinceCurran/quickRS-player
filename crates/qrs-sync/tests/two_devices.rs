//! Whole services, each with its own files, on this computer: paired with a code and synced over real connections.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use qrs_library::{Config, UserData};
use qrs_sync::service::FileJob;
use qrs_sync::{Host, Places, Service, What};
use serde_json::{Map, Value, json};

const ALL: What = What {
    songs: true,
    scores: true,
    settings: true,
};

/// A device's files, as the app holds them.
struct Files {
    root: PathBuf,
    userdata: Mutex<UserData>,
    config: Mutex<Config>,
    progress: Mutex<Map<String, Value>>,
    reviews: Mutex<BTreeMap<String, Vec<f64>>>,
    busy: AtomicBool,
    arrived: AtomicUsize,
    log: Mutex<Vec<String>>,
}

#[derive(Clone)]
struct App(Arc<Files>);

impl App {
    fn new(root: &Path) -> App {
        std::fs::create_dir_all(root.join("songs")).unwrap();
        App(Arc::new(Files {
            root: root.to_path_buf(),
            userdata: Mutex::new(UserData::load(root.join("userdata.json"))),
            config: Mutex::new(Config::load(root.join("config.json"))),
            progress: Default::default(),
            reviews: Default::default(),
            busy: AtomicBool::new(false),
            arrived: AtomicUsize::new(0),
            log: Default::default(),
        }))
    }

    fn start(&self, name: &str) -> Service {
        // (a free port each: the broadcasts of one test don't reach another's)
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let host = Box::new(self.clone());
        Service::start_on(
            host,
            self.0.root.join("sync"),
            name.into(),
            ALL,
            port,
            Ipv4Addr::LOCALHOST,
        )
        .unwrap()
    }

    fn song(&self, name: &str, data: &[u8], secs: u64) {
        let f = std::fs::File::create(self.0.root.join("songs").join(name)).unwrap();
        std::io::Write::write_all(&mut &f, data).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
    }

    fn songs(&self) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(self.0.root.join("songs"))
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }
}

impl Host for App {
    fn busy(&self) -> bool {
        self.0.busy.load(Ordering::Relaxed)
    }
    fn places(&self) -> Places {
        Places {
            shared: vec![self.0.root.join("songs")],
            others: vec![],
            into: self.0.root.join("songs"),
        }
    }
    fn userdata(&self, job: FileJob<UserData>) -> Result<(), String> {
        let mut u = self.0.userdata.lock().unwrap();
        if job(&mut u)? {
            u.save();
        }
        Ok(())
    }
    fn config(&self, job: FileJob<Config>) -> Result<(), String> {
        let mut c = self.0.config.lock().unwrap();
        if job(&mut c)? {
            c.save().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn progress(&self, job: FileJob<Map<String, Value>>) -> Result<(), String> {
        job(&mut self.0.progress.lock().unwrap()).map(|_| ())
    }
    fn reviews(&self) -> BTreeMap<String, Vec<f64>> {
        self.0.reviews.lock().unwrap().clone()
    }
    fn reviews_beyond(&self, have: &BTreeMap<String, Vec<f64>>) -> Value {
        let mut out = Map::new();
        for (k, v) in self.0.reviews.lock().unwrap().iter() {
            let new: Vec<f64> = v
                .iter()
                .filter(|t| !have.get(k).is_some_and(|h| h.contains(t)))
                .copied()
                .collect();
            if !new.is_empty() {
                out.insert(k.clone(), json!(new));
            }
        }
        Value::Object(out)
    }
    fn add_reviews(&self, runs: &Value) -> Result<(), String> {
        for (k, v) in runs.as_object().into_iter().flatten() {
            let new: Vec<f64> = serde_json::from_value(v.clone()).unwrap();
            self.0
                .reviews
                .lock()
                .unwrap()
                .entry(k.clone())
                .or_default()
                .extend(new);
        }
        Ok(())
    }
    fn songs_arrived(&self, count: usize, _into: &Path) {
        self.0.arrived.fetch_add(count, Ordering::Relaxed);
    }
    fn wake(&self) {}
    fn log(&self, line: &str) {
        self.0.log.lock().unwrap().push(line.into());
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "waited too long for: {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Pair `b` with `a`, by a's code.
fn pair(a: &Service, b: &Service) {
    a.show_code();
    let code = a.status().code.unwrap().0;
    b.pair(a.address(), &code);
    until("the pairing", || b.status().paired.is_some());
    assert!(b.status().paired.unwrap().0, "{:?}", b.status());
}

/// `b` asks for a sync, and it goes through.
fn sync(b: &Service) {
    let last = |s: &Service| s.status().peers.iter().map(|p| p.last).min().unwrap_or(0);
    let before = last(b);
    std::thread::sleep(Duration::from_millis(3));
    b.sync_now();
    until("a sync", || {
        last(b) > before && b.status().state == qrs_sync::State::Idle
    });
}

#[test]
fn two_devices_end_up_with_the_same_of_everything() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (App::new(&d.path().join("a")), App::new(&d.path().join("b")));
    let big: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    a.song("From the tab.feedpak", &big, 1000);
    a.song("Both.psarc", b"new", 2000);
    b.song("Both.psarc", b"old", 1000);
    b.song("Only here.psarc", b"b's", 1000);
    a.0.userdata
        .lock()
        .unwrap()
        .completed("Both.psarc|", "Lead", 900, 0.9, 1.0);
    b.0.userdata
        .lock()
        .unwrap()
        .completed("Both.psarc|", "Lead", 950, 0.95, 1.0);
    b.0.userdata
        .lock()
        .unwrap()
        .toggle_favorite(&["Both.psarc|".into()]);
    a.0.config.lock().unwrap().set("theme", "daylight");
    b.0.config.lock().unwrap().set("theme", "graphite");
    b.0.config.lock().unwrap().set("volume", 0.3);
    b.0.progress.lock().unwrap().insert(
        "Both.psarc||Lead".into(),
        json!([{"speed": 80, "level": 100, "acc": 0.9, "score": 5, "at": 10.0, "runs": 3}]),
    );
    a.0.reviews.lock().unwrap().insert("x|Lead".into(), vec![1.0]);
    b.0.reviews.lock().unwrap().insert("x|Lead".into(), vec![2.0]);

    let (sa, sb) = (a.start("fedora"), b.start("tablet"));
    pair(&sa, &sb);
    until("the first sync", || sb.status().peers.iter().any(|p| p.last > 0));
    assert_eq!(sa.status().peers[0].name, "tablet");
    assert_eq!(sb.status().peers[0].name, "fedora");
    assert_eq!(a.songs(), b.songs(), "{:?}", b.0.log.lock().unwrap());
    assert_eq!(a.songs().len(), 3);
    assert_eq!(b.songs()["Both.psarc"], b"new");
    assert_eq!(
        std::fs::read(b.0.root.join("sync/replaced/Both.psarc")).unwrap(),
        b"old"
    );
    assert_eq!(b.0.arrived.load(Ordering::Relaxed), 2);
    for x in [&a, &b] {
        let u = x.0.userdata.lock().unwrap();
        assert_eq!(u.top(&["Both.psarc|".into()], "Lead").len(), 2);
        assert_eq!(u.scores["Both.psarc|"]["lead"]["completions"], json!(2));
        assert_eq!(u.scores["Both.psarc|"]["lead"]["best"], json!(950));
        assert!(u.is_favorite(&["Both.psarc|".into()]));
        assert_eq!(x.0.config.lock().unwrap().str("theme", ""), "daylight");
        assert_eq!(
            x.0.progress.lock().unwrap()["Both.psarc||Lead"][0]["runs"],
            json!(3)
        );
        let mut r = x.0.reviews.lock().unwrap()["x|Lead"].clone();
        r.sort_by(f64::total_cmp);
        assert_eq!(r, [1.0, 2.0]);
    }
    assert!(
        a.0.config.lock().unwrap().get("volume").is_none(),
        "volumes stay put"
    );

    // more on both, then again: added once
    a.0.userdata.lock().unwrap().started("Both.psarc|", "Lead");
    b.0.userdata.lock().unwrap().started("Both.psarc|", "Lead");
    b.0.userdata
        .lock()
        .unwrap()
        .toggle_favorite(&["Both.psarc|".into()]);
    std::fs::remove_file(b.0.root.join("songs/Only here.psarc")).unwrap();
    sync(&sb);
    sync(&sb);
    for x in [&a, &b] {
        let u = x.0.userdata.lock().unwrap();
        assert_eq!(u.plays(&["Both.psarc|".into()]), 2);
        assert!(!u.is_favorite(&["Both.psarc|".into()]));
    }
    // a song deleted on one stays on the other, and isn't fetched again
    assert_eq!((a.songs().len(), b.songs().len()), (3, 2));
    assert_eq!(sb.status().gone, 1);
    sb.forget_gone();
    until("the song back", || b.songs().len() == 3);
}

#[test]
fn nothing_moves_while_a_song_is_open_or_once_unpaired() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (App::new(&d.path().join("a")), App::new(&d.path().join("b")));
    a.0.busy.store(true, Ordering::Relaxed);
    a.song("One.psarc", b"one", 1000);
    let (sa, sb) = (a.start("a"), b.start("b"));
    pair(&sa, &sb);
    until("a call", || sb.status().peers.iter().any(|p| p.near));
    assert!(b.songs().is_empty());
    a.0.busy.store(false, Ordering::Relaxed);
    sync(&sb);
    assert_eq!(b.songs().len(), 1);
    let id = sa.status().peers[0].id.clone();
    sa.unpair(&id);
    a.song("Two.psarc", b"two", 1000);
    sb.sync_now();
    until("being told", || !sb.status().peers[0].trouble.is_empty());
    assert_eq!(b.songs().len(), 1);
}

#[test]
fn guesses_run_out_and_a_restart_keeps_the_pairing() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (App::new(&d.path().join("a")), App::new(&d.path().join("b")));
    let (sa, sb) = (a.start("a"), b.start("b"));
    sa.show_code();
    let code = sa.status().code.unwrap().0;
    let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    for _ in 0..5 {
        sb.pair(sa.address(), &wrong);
        until("an answer", || !sb.status().pairing);
        assert!(!sb.status().paired.unwrap().0);
    }
    until("the code withdrawn", || sa.status().code.is_none());
    sb.pair(sa.address(), &code);
    until("an answer", || !sb.status().pairing);
    assert!(sb.status().peers.is_empty() && sa.status().peers.is_empty());
    pair(&sa, &sb);
    drop(sb);
    let sb = b.start("b");
    a.song("One.psarc", b"one", 1000);
    sync(&sb);
    assert_eq!(b.songs().len(), 1);
}

/// A connection cut at any point, again and again, loses and damages nothing, and what's missing arrives once it holds.
#[test]
fn a_bad_connection_loses_nothing() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (App::new(&d.path().join("a")), App::new(&d.path().join("b")));
    let song = |n: u32| -> Vec<u8> { (0..150_000u32).map(|i| (i * n % 253) as u8).collect() };
    for n in 1..6 {
        a.song(&format!("A{n}.psarc"), &song(n), 1000);
        b.song(&format!("B{n}.psarc"), &song(n + 50), 1000);
        a.0.userdata
            .lock()
            .unwrap()
            .completed(&format!("A{n}.psarc|"), "Lead", 100, 0.5, 1.0);
        b.0.userdata
            .lock()
            .unwrap()
            .completed("A1.psarc|", "Lead", 200 + n as i64, 0.6, 1.0);
    }
    let (sa, sb) = (a.start("a"), b.start("b"));
    // b reaches a through a go-between that breaks off after so many bytes
    let limit = Arc::new(AtomicUsize::new(usize::MAX));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (via, to, lim) = (l.local_addr().unwrap(), sa.address(), limit.clone());
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let s = TcpStream::connect(to).unwrap();
            let left = Arc::new(AtomicUsize::new(lim.load(Ordering::Relaxed)));
            for (mut from, mut into) in [(c.try_clone().unwrap(), s.try_clone().unwrap()), (s, c)] {
                let left = left.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = std::io::Read::read(&mut from, &mut buf) {
                        let have = left.load(Ordering::Relaxed);
                        if n == 0 || have < n || std::io::Write::write_all(&mut into, &buf[..n]).is_err() {
                            break;
                        }
                        left.fetch_sub(n, Ordering::Relaxed);
                    }
                    let _ = into.shutdown(std::net::Shutdown::Both);
                    let _ = from.shutdown(std::net::Shutdown::Both);
                });
            }
        }
    });
    sa.show_code();
    let code = sa.status().code.unwrap().0;
    b.0.busy.store(true, Ordering::Relaxed); // (paired, but no sync until the line is bad)
    sb.pair(SocketAddr::from(via), &code);
    until("the pairing", || sb.status().paired.is_some());
    b.0.busy.store(false, Ordering::Relaxed);
    let whole = |x: &App, last: &mut usize| {
        for (n, data) in x.songs() {
            if n.starts_with('.') {
                continue; // (one on its way)
            }
            let k: u32 = n[1..2].parse().unwrap();
            assert_eq!(data, song(if n.starts_with('A') { k } else { k + 50 }), "{n}");
        }
        assert!(x.songs().len() >= *last);
        *last = x.songs().len();
    };
    let (mut na, mut nb) = (5, 5);
    for cut in [10, 300, 700, 1500, 4000, 9000, 60_000, 200_000, 420_000, 700_000] {
        limit.store(cut, Ordering::Relaxed);
        let before = b.0.log.lock().unwrap().len();
        sb.sync_now();
        until("the break", || {
            b.0.log.lock().unwrap()[before..]
                .iter()
                .any(|l| l.contains("with a"))
        });
        until("both done", || {
            sa.status().state == qrs_sync::State::Idle && sb.status().state == qrs_sync::State::Idle
        });
        whole(&a, &mut na);
        whole(&b, &mut nb);
    }
    limit.store(usize::MAX, Ordering::Relaxed);
    sync(&sb);
    assert_eq!(a.songs(), b.songs());
    assert_eq!(a.songs().len(), 10);
    for x in [&a, &b] {
        let u = x.0.userdata.lock().unwrap();
        assert_eq!(u.scores["A1.psarc|"]["lead"]["completions"], json!(6));
        assert_eq!(u.scores["A5.psarc|"]["lead"]["completions"], json!(1));
    }
}
