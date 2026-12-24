//! The song files shared: which there are, which another device's are missing here, and putting one in place.
//!
//! Files are told apart by what's in them (SHA-256), and matched by name: scores are kept by file name, so a song
//! keeps its name on every device. The same name with something else in it (a song made again from its tab) is
//! replaced by the newer, the older kept in `<data>/sync/replaced`. A song that was here and isn't any more was
//! deleted, or its drive is unplugged: it isn't fetched again unless asked for (`forget_gone`), and is never deleted
//! anywhere else.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qrs_library::paths::{JsonFile, read_json_file, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The files shared.
pub const EXTENSIONS: [&str; 3] = ["psarc", "feedpak", "sloppak"];
/// A file bigger than this isn't a song.
pub const MAX_SIZE: u64 = 2 << 30;
/// Times within this are the same moment (some file systems keep whole seconds, some two).
const SAME_MS: u64 = 2000;

/// A song file, as told to another device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub name: String,
    pub size: u64,
    /// SHA-256, hex.
    pub hash: String,
    /// When it was last changed, ms since 1970.
    pub time: u64,
}

/// A file name another device sent, made safe to write here and the same on every system: no folders, none of the
/// characters Windows and Android refuse. None: not a song file's name.
pub fn safe_name(name: &str) -> Option<String> {
    if name.contains(['/', '\\']) {
        return None;
    }
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_start_matches('.').to_string();
    let (stem, ext) = s.rsplit_once('.')?;
    // (names Windows keeps for its devices)
    let bare = stem.split('.').next().unwrap_or("").trim().to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&bare.as_str())
        || (bare.len() == 4 && (bare.starts_with("COM") || bare.starts_with("LPT")));
    let fine = !stem.trim().is_empty()
        && !device
        && s.len() <= 240
        && EXTENSIONS.contains(&ext.to_lowercase().as_str());
    fine.then_some(s)
}

/// What a song file is matched by: its safe name, whatever the case.
fn key(name: &str) -> Option<String> {
    safe_name(name).map(|n| n.to_lowercase())
}

fn ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(crate::hex(&h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

/// The songs here, and what's remembered about them (`<data>/sync/songs.json`).
#[derive(Debug, Default)]
pub struct Songs {
    file: PathBuf,
    /// Song name (`key`) -> the song and where it is.
    pub here: BTreeMap<String, (Song, PathBuf)>,
    /// Names in the library's other folders (the game's own): there already, not shared.
    elsewhere: HashSet<String>,
    /// Path -> (size, time, hash), so a file is only read when it changed.
    hashes: HashMap<String, (u64, u64, String)>,
    /// Song name -> hash: here at the last look, and gone since.
    seen: BTreeMap<String, String>,
    gone: BTreeMap<String, String>,
}

impl Songs {
    pub fn load(file: PathBuf) -> Songs {
        let mut s = Songs {
            file,
            ..Default::default()
        };
        if let JsonFile::Object(m) = read_json_file(&s.file) {
            let get = |k: &str| m.get(k).cloned().unwrap_or(Value::Null);
            s.hashes = serde_json::from_value(get("hashes")).unwrap_or_default();
            s.seen = serde_json::from_value(get("seen")).unwrap_or_default();
            s.gone = serde_json::from_value(get("gone")).unwrap_or_default();
        }
        s
    }

    fn save(&self) {
        let v = serde_json::json!({"hashes": self.hashes, "seen": self.seen, "gone": self.gone});
        let _ = write_atomic(&self.file, &v.to_string());
    }

    /// Look through the folders: `shared` ones, and `others` whose songs are only counted as there. `go_on` is asked
    /// between files (false: stop, and nothing is changed). Folder packs (a song as a folder) aren't shared.
    pub fn refresh(&mut self, shared: &[PathBuf], others: &[PathBuf], go_on: &dyn Fn() -> bool) -> bool {
        let mut here: BTreeMap<String, (Song, PathBuf)> = BTreeMap::new();
        let mut hashes = HashMap::new();
        for path in qrs_library::scan::find_song_files(shared) {
            if !go_on() {
                return false;
            }
            // (find_song_files adds the game's own songs.psarc beside a dlc folder: not one of the folders' files)
            if !shared.iter().any(|d| path.starts_with(d)) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(String::from) else {
                continue;
            };
            let (Some(k), Ok(md)) = (key(&name), std::fs::metadata(&path)) else {
                continue;
            };
            if !md.is_file() || md.len() == 0 || md.len() > MAX_SIZE {
                continue;
            }
            let (size, time) = (md.len(), md.modified().map_or(0, ms));
            let id = path.to_string_lossy().into_owned();
            let hash = match self.hashes.get(&id) {
                Some((s, t, h)) if (*s, *t) == (size, time) => h.clone(),
                _ => match hash_file(&path) {
                    Ok(h) => h,
                    Err(_) => continue,
                },
            };
            hashes.insert(id, (size, time, hash.clone()));
            // (the same name in two folders: the newer)
            if here.get(&k).is_none_or(|(s, _)| s.time < time) {
                here.insert(
                    k,
                    (
                        Song {
                            name,
                            size,
                            hash,
                            time,
                        },
                        path,
                    ),
                );
            }
        }
        self.elsewhere = qrs_library::scan::find_song_files(others)
            .iter()
            .filter_map(|p| key(p.file_name()?.to_str()?))
            .collect();
        let held: HashSet<&str> = here.values().map(|(s, _)| s.hash.as_str()).collect();
        for (k, h) in &self.seen {
            if !here.contains_key(k) && !held.contains(h.as_str()) {
                self.gone.insert(k.clone(), h.clone());
            }
        }
        self.gone
            .retain(|k, h| !here.contains_key(k) && !held.contains(h.as_str()));
        self.seen = here
            .iter()
            .map(|(k, (s, _))| (k.clone(), s.hash.clone()))
            .collect();
        self.here = here;
        self.hashes = hashes;
        self.save();
        true
    }

    /// The songs here, to tell another device.
    pub fn list(&self) -> Vec<Song> {
        self.here.values().map(|(s, _)| s.clone()).collect()
    }

    pub fn path_of(&self, hash: &str) -> Option<(Song, PathBuf)> {
        self.here.values().find(|(s, _)| s.hash == hash).cloned()
    }

    /// Those of another device's songs to fetch: not here under any name, nor deleted here; or here in an older
    /// version.
    pub fn wanted(&self, theirs: &[Song]) -> Vec<Song> {
        let held: HashSet<&str> = self.here.values().map(|(s, _)| s.hash.as_str()).collect();
        let gone: HashSet<&str> = self.gone.values().map(String::as_str).collect();
        let mut names = HashSet::new();
        theirs
            .iter()
            .filter(|s| {
                let Some(k) = key(&s.name) else { return false };
                let fits = s.size > 0
                    && s.size <= MAX_SIZE
                    && crate::unhex::<32>(&s.hash).is_some()
                    && !held.contains(s.hash.as_str())
                    && !gone.contains(s.hash.as_str())
                    && !self.gone.contains_key(&k)
                    && !self.elsewhere.contains(&k)
                    && self
                        .here
                        .get(&k)
                        .is_none_or(|(mine, _)| s.time > mine.time.saturating_add(SAME_MS));
                fits && names.insert(k)
            })
            .cloned()
            .collect()
    }

    /// Songs deleted here that another device may still have.
    pub fn gone(&self) -> usize {
        self.gone.len()
    }

    pub fn forget_gone(&mut self) {
        self.gone.clear();
        self.save();
    }

    /// Start receiving `song`, to go in `into` (or over the older version of it, wherever that is).
    pub fn receive(&self, song: &Song, into: &Path) -> Result<Incoming, String> {
        let name = safe_name(&song.name).ok_or("not a song file's name")?;
        let old = key(&song.name)
            .and_then(|k| self.here.get(&k))
            .map(|(_, p)| p.clone());
        let to = old.clone().unwrap_or_else(|| into.join(&name));
        let dir = to.parent().unwrap_or(into);
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = dir.join(format!(".{}.part", crate::hex(&crate::random::<8>())));
        let file = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Incoming {
            song: song.clone(),
            file: Some(file),
            tmp,
            to,
            replaces: old,
            hash: Sha256::new(),
            got: 0,
        })
    }

    /// A song received whole: kept as one of the songs here.
    pub fn received(&mut self, song: &Song, path: &Path) {
        if let (Some(k), Ok(md)) = (key(&song.name), std::fs::metadata(path)) {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let time = md.modified().map_or(0, ms);
            let song = Song {
                name,
                time,
                ..song.clone()
            };
            let id = path.to_string_lossy().into_owned();
            self.hashes.insert(id, (song.size, time, song.hash.clone()));
            self.seen.insert(k.clone(), song.hash.clone());
            self.here.insert(k, (song, path.to_path_buf()));
            self.save();
        }
    }
}

/// A song being received: a hidden file beside where it goes, gone again if it isn't finished.
pub struct Incoming {
    song: Song,
    file: Option<std::fs::File>,
    tmp: PathBuf,
    to: PathBuf,
    replaces: Option<PathBuf>,
    hash: Sha256,
    got: u64,
}

impl Incoming {
    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        self.got += data.len() as u64;
        if self.got > self.song.size {
            return Err("more was sent than the song has".into());
        }
        self.hash.update(data);
        self.file
            .as_mut()
            .ok_or("already finished")?
            .write_all(data)
            .map_err(|e| e.to_string())
    }

    pub fn whole(&self) -> bool {
        self.got == self.song.size
    }

    /// Everything's there: checked against what was promised, then put in place. An older version of it goes to
    /// `replaced` first. Returns where the song is.
    pub fn finish(mut self, replaced: &Path) -> Result<PathBuf, String> {
        let hash = crate::hex(&std::mem::take(&mut self.hash).finalize());
        if !self.whole() || hash != self.song.hash {
            return Err("it didn't arrive whole".into());
        }
        let file = self.file.take().ok_or("already finished")?;
        let time = UNIX_EPOCH + Duration::from_millis(self.song.time);
        let _ = file.set_modified(time); // (not every Android folder lets an app set it)
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        if let Some(old) = self.replaces.take().filter(|p| p.is_file()) {
            std::fs::create_dir_all(replaced).map_err(|e| e.to_string())?;
            let keep = replaced.join(old.file_name().unwrap_or_default());
            std::fs::copy(&old, &keep).map_err(|e| format!("couldn't keep the older version: {e}"))?;
        } else if self.to.exists() {
            return Err(format!("{} is there already", self.to.display()));
        }
        std::fs::rename(&self.tmp, &self.to).map_err(|e| format!("{}: {e}", self.to.display()))?;
        Ok(self.to.clone())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.tmp); // (moved into place: nothing there)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, name: &str, data: &str, time: u64) {
        std::fs::create_dir_all(dir).unwrap();
        let f = std::fs::File::create(dir.join(name)).unwrap();
        (&f).write_all(data.as_bytes()).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(time)).unwrap();
    }

    fn songs(root: &Path) -> Songs {
        let mut s = Songs::load(root.join("songs.json"));
        assert!(s.refresh(&[root.join("songs")], &[], &|| true));
        s
    }

    fn fetch(from: &Songs, to: &mut Songs, root: &Path, s: &Song) -> Result<PathBuf, String> {
        let data = std::fs::read(from.path_of(&s.hash).unwrap().1).unwrap();
        let mut i = to.receive(s, &root.join("songs"))?;
        i.write(&data)?;
        let p = i.finish(&root.join("replaced"))?;
        to.received(s, &p);
        Ok(p)
    }

    #[test]
    fn names_from_another_device_stay_in_the_folder() {
        for bad in [
            "../x.psarc",
            "a/b.psarc",
            "a\\b.psarc",
            "x.exe",
            ".psarc",
            "nul.psarc",
            "x",
            "/etc/x.psarc",
        ] {
            assert_eq!(safe_name(bad), None, "{bad}");
        }
        assert_eq!(
            safe_name("What? (live).feedpak").as_deref(),
            Some("What_ (live).feedpak")
        );
        assert_eq!(safe_name("..x.psarc").as_deref(), Some("x.psarc"));
    }

    #[test]
    fn what_is_missing_or_newer_is_fetched_and_the_older_kept() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        put(&a.join("songs"), "One.psarc", "one", 100);
        put(&a.join("songs/sub"), "Two?.feedpak", "two, newer", 200);
        put(&b.join("songs"), "two_.FEEDPAK", "two", 100);
        put(&b.join("songs"), "Renamed.psarc", "one", 100);
        let (sa, mut sb) = (songs(&a), songs(&b));
        let want = sb.wanted(&sa.list());
        assert_eq!(want.len(), 1, "{want:?}"); // (One is here under another name)
        let p = fetch(&sa, &mut sb, &b, &want[0]).unwrap();
        assert_eq!(p, b.join("songs/two_.FEEDPAK"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two, newer");
        assert_eq!(
            std::fs::read_to_string(b.join("replaced/two_.FEEDPAK")).unwrap(),
            "two"
        );
        // both ways, nothing more to do
        assert!(songs(&b).wanted(&sa.list()).is_empty());
        assert!(sa.wanted(&songs(&b).list()).is_empty());
    }

    #[test]
    fn a_song_deleted_here_stays_deleted_until_asked_for() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        put(&a.join("songs"), "One.psarc", "one", 100);
        put(&b.join("songs"), "One.psarc", "one", 100);
        let sa = songs(&a);
        songs(&b);
        std::fs::remove_file(b.join("songs/One.psarc")).unwrap();
        let mut sb = songs(&b);
        assert!(sb.wanted(&sa.list()).is_empty());
        assert_eq!((sb.gone(), sa.gone()), (1, 0));
        sb.forget_gone();
        assert_eq!(songs(&b).wanted(&sa.list()).len(), 1);
    }

    #[test]
    fn a_damaged_or_cut_short_song_never_lands() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        put(&a.join("songs"), "One.psarc", "one", 100);
        let (s, sb) = (songs(&a).list().remove(0), songs(&b));
        for sent in ["onf", "on"] {
            let mut i = sb.receive(&s, &b.join("songs")).unwrap();
            i.write(sent.as_bytes()).unwrap();
            assert!(i.finish(&b.join("replaced")).is_err());
        }
        assert!(
            sb.receive(&s, &b.join("songs"))
                .unwrap()
                .write(b"one and more")
                .is_err()
        );
        assert_eq!(std::fs::read_dir(b.join("songs")).unwrap().count(), 0);
    }
}
