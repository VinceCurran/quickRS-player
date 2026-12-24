//! What two devices agree on, entry by entry, merged so that the order of syncing never matters and nothing is lost:
//!
//! - registers (a favourite, a setting): the newest change wins; a removal is a change too.
//! - counts (plays): each device's own share is kept apart and the total is their sum, so three devices syncing in any
//!   order never count a play twice.
//! - joins (best runs, last played): the two are combined (`map::join`), e.g. the best three of both.
//!
//! `Track` ties a document to a local file. The file carries a mark (a number) naming the state sync last wrote into
//! it, and the track keeps what that state was: a change since then is the player's own. A file that lost its mark
//! was damaged and started afresh: what it lacks was not removed by anyone, so it's filled in again.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// A register: its value (None: removed), when it changed, and on which device.
#[derive(Clone, Debug, PartialEq)]
pub struct Reg {
    pub v: Option<Value>,
    pub t: u64,
    pub d: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub regs: BTreeMap<String, Reg>,
    /// Entry -> device -> its share.
    pub counts: BTreeMap<String, BTreeMap<String, i64>>,
    pub joins: BTreeMap<String, Value>,
}

/// A local file as entries. The registers keep the file's order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flat {
    pub regs: Map<String, Value>,
    pub counts: BTreeMap<String, i64>,
    pub joins: BTreeMap<String, Value>,
}

/// A value as text with its keys sorted: the same on every device.
pub fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let inner: Vec<String> = keys
                .iter()
                .map(|k| format!("{}:{}", Value::String((*k).clone()), canonical(&m[*k])))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canonical).collect::<Vec<_>>().join(",")),
        v => v.to_string(),
    }
}

impl Reg {
    /// Which of two changes stands: the newer; at the same moment, one both devices pick alike.
    fn beats(&self, o: &Reg) -> bool {
        let text = |r: &Reg| r.v.as_ref().map(canonical).unwrap_or_default();
        (self.t, &self.d)
            .cmp(&(o.t, &o.d))
            .then_with(|| text(self).cmp(&text(o)))
            .is_gt()
    }
}

impl Doc {
    pub fn total(&self, key: &str) -> i64 {
        self.counts
            .get(key)
            .map_or(0, |m| m.values().fold(0i64, |a, b| a.saturating_add(*b)))
    }

    /// Take in another device's document. `a.merge(b)` and `b.merge(a)` end up the same.
    pub fn merge(&mut self, o: &Doc) {
        for (k, r) in &o.regs {
            match self.regs.get_mut(k) {
                Some(mine) => {
                    if r.beats(mine) {
                        *mine = r.clone();
                    }
                }
                None => {
                    self.regs.insert(k.clone(), r.clone());
                }
            }
        }
        for (k, m) in &o.counts {
            let mine = self.counts.entry(k.clone()).or_default();
            for (d, n) in m {
                let e = mine.entry(d.clone()).or_insert(0);
                *e = (*e).max(*n);
            }
        }
        for (k, v) in &o.joins {
            self.join(k, v);
        }
    }

    fn join(&mut self, k: &str, v: &Value) {
        let new = match self.joins.get(k) {
            Some(mine) => crate::map::join(k, mine, v),
            None => v.clone(),
        };
        self.joins.insert(k.to_string(), new);
    }

    /// The entries as a local file should hold them.
    pub fn flat(&self) -> Flat {
        let mut live: Vec<(&String, &Reg)> = self.regs.iter().filter(|(_, r)| r.v.is_some()).collect();
        live.sort_by(|a, b| a.1.t.cmp(&b.1.t).then(a.0.cmp(b.0)));
        let mut f = Flat {
            regs: live
                .into_iter()
                .filter_map(|(k, r)| Some((k.clone(), r.v.clone()?)))
                .collect(),
            counts: self.counts.keys().map(|k| (k.clone(), self.total(k))).collect(),
            joins: self.joins.clone(),
        };
        crate::map::tidy(&mut f);
        f
    }

    pub fn to_json(&self) -> Value {
        let regs: Map<String, Value> = self
            .regs
            .iter()
            .map(|(k, r)| (k.clone(), json!([r.v, r.t, r.d])))
            .collect();
        json!({"regs": regs, "counts": self.counts, "joins": self.joins})
    }

    /// A document from a file or another device; entries that don't make sense are left out.
    pub fn from_json(v: &Value) -> Doc {
        let mut d = Doc::default();
        let section = |k: &str| v.get(k).and_then(Value::as_object).into_iter().flatten();
        for (k, r) in section("regs") {
            let Some([val, t, dev]) = r
                .as_array()
                .and_then(|a| <&[Value; 3]>::try_from(a.as_slice()).ok())
            else {
                continue;
            };
            if let (Some(t), Some(dev)) = (t.as_u64(), dev.as_str()) {
                let reg = Reg {
                    v: (!val.is_null()).then(|| val.clone()),
                    t,
                    d: dev.to_string(),
                };
                d.regs.insert(k.clone(), reg);
            }
        }
        for (k, m) in section("counts") {
            let m: BTreeMap<String, i64> = m
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(d, n)| Some((d.clone(), n.as_i64().filter(|n| *n >= 0)?)))
                .collect();
            d.counts.insert(k.clone(), m);
        }
        for (k, v) in section("joins") {
            if crate::map::sound(k, v) {
                d.joins.insert(k.clone(), v.clone());
            }
        }
        d
    }

    /// The same for two devices exactly when they hold the same.
    pub fn digest(&self) -> String {
        crate::hex(&Sha256::digest(canonical(&self.to_json()).as_bytes()))
    }
}

impl Flat {
    fn to_json(&self) -> Value {
        json!({"regs": self.regs, "counts": self.counts, "joins": self.joins})
    }

    fn from_json(v: &Value) -> Flat {
        let part = |k: &str| v.get(k).cloned().unwrap_or_default();
        Flat {
            regs: part("regs").as_object().cloned().unwrap_or_default(),
            counts: serde_json::from_value(part("counts")).unwrap_or_default(),
            joins: serde_json::from_value(part("joins")).unwrap_or_default(),
        }
    }
}

/// How far ahead of this device's clock another's may be and still move it: past this its clock is plainly wrong.
const AHEAD: u64 = 365 * 86_400 * 1000;

/// A document and the local file it goes with.
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub doc: Doc,
    /// The newest change seen: the next one is stamped after it, whatever the clocks say.
    clock: u64,
    /// The last mark given.
    mark: u64,
    /// The file as sync left it at the last two marks (two: a stop between saving this and saving the file).
    left: BTreeMap<u64, Flat>,
}

impl Track {
    /// The track as saved; a missing or damaged one starts afresh (an error: there but not readable now).
    pub fn load(path: &Path) -> Result<Track, String> {
        use qrs_library::paths::{JsonFile, read_json_file};
        let m = match read_json_file(path) {
            JsonFile::Object(m) => m,
            JsonFile::Missing | JsonFile::Bad => return Ok(Track::default()),
            JsonFile::Unreadable(e) => return Err(e),
        };
        let n = |k: &str| m.get(k).and_then(Value::as_u64).unwrap_or(0);
        Ok(Track {
            doc: m.get("doc").map(Doc::from_json).unwrap_or_default(),
            clock: n("clock"),
            mark: n("mark"),
            left: m
                .get("left")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k.parse().ok()?, Flat::from_json(v))))
                .collect(),
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let left: Map<String, Value> = self
            .left
            .iter()
            .map(|(k, f)| (k.to_string(), f.to_json()))
            .collect();
        let v = json!({"doc": self.doc.to_json(), "clock": self.clock, "mark": self.mark, "left": left});
        qrs_library::paths::write_atomic(path, &v.to_string()).map_err(|e| e.to_string())
    }

    /// Bring the document up to date with the local file (`local`, carrying `mark`), take in `remote`, and say what
    /// the file should hold now and its new mark (None: it's right as it is). `me` is this device's id; `first` puts
    /// what the file held before it was ever synced behind the other device's (0) or ahead of a device that joins
    /// (1). The caller saves the track before it writes the file.
    pub fn reconcile(
        &mut self,
        local: &Flat,
        mark: Option<u64>,
        remote: Option<&Doc>,
        me: &str,
        first: u64,
        now: u64,
    ) -> Option<(Flat, u64)> {
        let base = mark.and_then(|m| self.left.get(&m)).cloned();
        let mut early = first * 1_000_000;
        for (k, v) in &local.regs {
            let known = self.doc.regs.get(k);
            if known.is_some_and(|r| r.v.as_ref() == Some(v)) {
                continue;
            }
            if base.as_ref().is_some_and(|b| b.regs.get(k) == Some(v)) {
                continue; // (not changed here: another device's change is on its way into the file)
            }
            if mark.is_none() && known.is_some_and(|r| r.v.is_some()) {
                continue; // (a file started afresh: its defaults aren't changes)
            }
            let t = if mark.is_none() && known.is_none() {
                early += 1;
                early
            } else {
                self.tick(now)
            };
            self.set(k, Some(v.clone()), t, me);
        }
        if let Some(b) = &base {
            for k in b.regs.keys().filter(|k| !local.regs.contains_key(*k)) {
                if self.doc.regs.get(k).is_some_and(|r| r.v.is_some()) {
                    let t = self.tick(now);
                    self.set(k, None, t, me);
                }
            }
        }
        for (k, n) in &local.counts {
            let before = match &base {
                Some(b) => b.counts.get(k).copied().unwrap_or(0),
                None => self.doc.total(k),
            };
            if *n > before {
                let share = self.doc.counts.entry(k.clone()).or_default();
                *share.entry(me.to_string()).or_insert(0) += n - before;
            }
        }
        for (k, v) in &local.joins {
            self.doc.join(k, v);
        }
        if let Some(r) = remote {
            self.doc.merge(r);
            let newest = r
                .regs
                .values()
                .map(|x| x.t)
                .filter(|t| *t <= now.saturating_add(AHEAD));
            self.clock = newest.fold(self.clock, u64::max);
        }
        let want = self.doc.flat();
        if let (Some(m), true) = (mark.filter(|_| base.is_some()), want == *local) {
            // (the file is right as it is: what changed in it since the mark has been counted)
            self.left.insert(m, want);
            return None;
        }
        self.mark = self.mark.max(mark.unwrap_or(0)) + 1;
        self.left.retain(|m, _| Some(*m) == mark);
        self.left.insert(self.mark, want.clone());
        Some((want, self.mark))
    }

    fn tick(&mut self, now: u64) -> u64 {
        self.clock = now.max(self.clock + 1);
        self.clock
    }

    fn set(&mut self, k: &str, v: Option<Value>, t: u64, me: &str) {
        let reg = Reg {
            v,
            t,
            d: me.to_string(),
        };
        self.doc.regs.insert(k.to_string(), reg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device: its file and its track.
    #[derive(Clone, Default)]
    struct Dev {
        id: &'static str,
        first: u64,
        file: Flat,
        mark: Option<u64>,
        track: Track,
    }

    impl Dev {
        fn new(id: &'static str, first: u64) -> Dev {
            Dev {
                id,
                first,
                ..Default::default()
            }
        }
        fn step(&mut self, remote: Option<&Doc>, now: u64) -> Doc {
            if let Some((f, m)) = self
                .track
                .reconcile(&self.file, self.mark, remote, self.id, self.first, now)
            {
                self.file = f;
                self.mark = Some(m);
            }
            self.track.doc.clone()
        }
        fn set(&mut self, k: &str, v: Value) {
            self.file.regs.insert(k.into(), v);
        }
        fn play(&mut self, k: &str, n: i64) {
            *self.file.counts.entry(k.into()).or_insert(0) += n;
        }
    }

    fn sync(a: &mut Dev, b: &mut Dev, now: u64) {
        let da = a.step(None, now);
        let db = b.step(Some(&da), now);
        a.step(Some(&db), now);
        assert_eq!(a.track.doc.digest(), b.track.doc.digest());
        assert_eq!(a.file, b.file);
    }

    #[test]
    fn plays_add_up_once_whatever_the_order() {
        let (mut a, mut b, mut c) = (Dev::new("a", 1), Dev::new("b", 0), Dev::new("c", 0));
        a.play("plays\u{1f}s", 5);
        b.play("plays\u{1f}s", 2);
        sync(&mut a, &mut b, 10);
        sync(&mut b, &mut c, 20);
        sync(&mut c, &mut a, 30);
        assert_eq!(a.file.counts["plays\u{1f}s"], 7);
        c.play("plays\u{1f}s", 1);
        a.play("plays\u{1f}s", 1);
        for t in 0..3 {
            sync(&mut a, &mut b, 40 + t);
            sync(&mut b, &mut c, 50 + t);
            sync(&mut c, &mut a, 60 + t);
        }
        assert_eq!(
            (a.file.counts["plays\u{1f}s"], b.file.counts["plays\u{1f}s"]),
            (9, 9)
        );
    }

    #[test]
    fn the_newest_change_wins_and_removals_travel() {
        let (mut a, mut b) = (Dev::new("a", 1), Dev::new("b", 0));
        a.set("theme", json!("dark"));
        b.set("theme", json!("light"));
        b.set("fav\u{1f}x", json!(true));
        sync(&mut a, &mut b, 100);
        // (at the first sync the device that showed the code keeps its setting; nothing is dropped)
        assert_eq!(b.file.regs["theme"], json!("dark"));
        assert!(a.file.regs.contains_key("fav\u{1f}x"));
        b.set("theme", json!("grey"));
        a.file.regs.shift_remove("fav\u{1f}x");
        sync(&mut a, &mut b, 200);
        assert_eq!(a.file.regs["theme"], json!("grey"));
        assert!(!b.file.regs.contains_key("fav\u{1f}x"));
        // (and back again, on a clock an hour behind)
        b.set("fav\u{1f}x", json!(true));
        sync(&mut a, &mut b, 50);
        assert!(a.file.regs.contains_key("fav\u{1f}x"));
    }

    #[test]
    fn a_file_started_afresh_is_filled_in_and_removes_nothing() {
        let (mut a, mut b) = (Dev::new("a", 1), Dev::new("b", 0));
        a.set("fav\u{1f}x", json!(true));
        a.set("theme", json!("dark"));
        a.play("plays\u{1f}s", 40);
        sync(&mut a, &mut b, 10);
        a.file = Flat::default();
        a.mark = None;
        a.set("theme", json!("default"));
        sync(&mut a, &mut b, 20);
        assert_eq!(a.file.regs["theme"], json!("dark"));
        assert!(b.file.regs.contains_key("fav\u{1f}x"));
        assert_eq!(a.file.counts["plays\u{1f}s"], 40);
    }

    /// Stopped after the track was saved and before the file was: neither the other device's change nor a count is
    /// taken for the player's own.
    #[test]
    fn a_stop_between_the_two_saves_changes_nothing() {
        let (mut a, mut b) = (Dev::new("a", 1), Dev::new("b", 0));
        a.set("theme", json!("dark"));
        a.play("plays\u{1f}s", 3);
        sync(&mut a, &mut b, 10);
        b.set("theme", json!("light"));
        b.play("plays\u{1f}s", 1);
        let db = b.step(None, 20);
        let before = (a.file.clone(), a.mark);
        a.step(Some(&db), 20);
        (a.file, a.mark) = before;
        sync(&mut a, &mut b, 30);
        assert_eq!(a.file.regs["theme"], json!("light"));
        assert_eq!(a.file.counts["plays\u{1f}s"], 4);
    }

    #[test]
    fn a_track_reads_back_as_saved() {
        let mut a = Dev::new("a", 1);
        a.set("theme", json!({"b": 1.25, "a": [1, null]}));
        a.play("plays\u{1f}s", 3);
        a.file
            .joins
            .insert("recent\u{1f}s".into(), json!(1_765_000_000.123_456_7));
        a.step(None, 10);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.json");
        a.track.save(&p).unwrap();
        let t = Track::load(&p).unwrap();
        assert_eq!(t.doc, a.track.doc);
        assert_eq!(
            (t.clock, t.mark, &t.left),
            (a.track.clock, a.track.mark, &a.track.left)
        );
        assert_eq!(t.doc.digest(), a.track.doc.digest());
    }
}
