//! userdata.json, progress.json and config.json as the entries of a `doc::Doc`, and back. An entry's key is its kind
//! and its parts, split by a character no name has. What isn't listed here stays on its own device: the sound
//! devices, volumes, timing, folders, window and text sizes, and the amp room's sounds (their captures are files here).

use std::collections::{BTreeMap, BTreeSet};

use qrs_library::userdata::{Lick, TOP_N};
use qrs_library::{Config, UserData};
use serde_json::{Map, Value, json};

use crate::doc::{Doc, Flat, canonical};

const SEP: char = '\u{1f}';

/// The mark sync leaves in a file (`doc::Track`): a key the rest of quickRS keeps and ignores.
pub const MARK: &str = "sync_mark";

/// config.json's keys that are the same on every device.
pub const SETTINGS: &[&str] = &[
    // the look
    "theme",
    "dark_theme",
    "knobs",
    "string_colors",
    "show_fingers",
    "note_view",
    "notation",
    "chord_numerals",
    // the player
    "tiles",
    "tiles_collapsed",
    "lyrics_next",
    "lyrics_tile_auto",
    "shapes",
    "shapes_tile_source",
    "tuner_face",
    "countdown",
    "song_click",
    "speed_ladder",
    "auto_level",
    "dd_auto",
    "dd_start",
    "frets_from_capo",
    "play_without_capo",
    "last_arrangement",
    "select_preview",
    "song_synth",
    // the tab
    "tab_score",
    "tab_lyrics",
    "tab_even",
    "tab_full_score",
    "tab_full_faded",
    "tab_full_shapes",
    "pdf_as_levelled",
    // the highway
    "view_highway",
    "hw_backdrop",
    "hw_size",
    "hw_colours",
    "hw_gem",
    "hw_notes",
    "hw_shade",
    "hw_glow",
    "hw_speed",
    "hw_invert",
    "hw_camera",
    "hw_lyrics",
    "hw_full_score",
    "hw_full_shapes",
    "hw_rs_lights",
    "hw_rs_crowd",
    "hw_rs_tones",
    "hw_rs_sections",
    "hw_rs_beats",
];

fn key(parts: &[&str]) -> Option<String> {
    parts
        .iter()
        .all(|p| !p.contains(SEP))
        .then(|| parts.join(&SEP.to_string()))
}

fn parts(k: &str) -> Vec<&str> {
    k.split(SEP).collect()
}

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

// -- joins ------------------------------------------------------------------------------------------------------------

/// Two devices' values of a join, combined: the same whichever comes first, and nothing new when they're the same.
pub fn join(k: &str, a: &Value, b: &Value) -> Value {
    // (of two that tie, the one both devices pick alike)
    let pick = |first: Option<std::cmp::Ordering>| {
        let o = first.unwrap_or(std::cmp::Ordering::Equal);
        if o.then_with(|| canonical(a).cmp(&canonical(b))).is_ge() {
            a.clone()
        } else {
            b.clone()
        }
    };
    match parts(k)[0] {
        "recent" => pick(a.as_f64().partial_cmp(&b.as_f64())),
        "alias" => {
            let all: BTreeSet<&str> = [a, b]
                .iter()
                .flat_map(|v| v.as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            json!(all)
        }
        "score" => join_score(a, b),
        // (progress.json's best at a speed: the better, of equals the older)
        "best" => pick(f(a, "acc").partial_cmp(&f(b, "acc")).map(|o| {
            o.then_with(|| {
                f(b, "at")
                    .partial_cmp(&f(a, "at"))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        })),
        _ => pick(f(a, "at").partial_cmp(&f(b, "at"))),
    }
}

/// A part's record: the best three runs of both, the better best, the later last.
fn join_score(a: &Value, b: &Value) -> Value {
    let mut out = Map::new();
    let runs = |v: &Value| v.get("top").and_then(Value::as_array).cloned();
    if runs(a).is_some() || runs(b).is_some() {
        let mut top: Vec<Value> = [a, b].iter().filter_map(|v| runs(v)).flatten().collect();
        top.sort_by(|x, y| {
            let score = |v: &Value| v.get("score").and_then(Value::as_i64).unwrap_or(0);
            let at = |v: &Value| f(v, "at").unwrap_or(0.0);
            score(y)
                .cmp(&score(x))
                .then(at(x).total_cmp(&at(y)))
                .then_with(|| canonical(x).cmp(&canonical(y)))
        });
        top.dedup();
        top.truncate(TOP_N);
        out.insert("top".into(), Value::Array(top));
    }
    let rank = |v: &Value| {
        let best = v.get("best").and_then(Value::as_i64)?;
        Some((best, (f(v, "speed").unwrap_or(1.0) * 1000.0).round() as i64))
    };
    let better = if rank(a) >= rank(b) { a } else { b };
    for k in ["best", "speed"] {
        if let Some(v) = better.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    for k in ["best_acc", "last"] {
        if let Some(v) = f(a, k).into_iter().chain(f(b, k)).reduce(f64::max) {
            out.insert(k.into(), json!(v));
        }
    }
    Value::Object(out)
}

/// Whether a join from another device has the shape it should.
pub fn sound(k: &str, v: &Value) -> bool {
    match parts(k)[0] {
        "recent" => v.is_number(),
        "alias" => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        "score" | "best" | "dd" | "loop" => v.is_object(),
        _ => false,
    }
}

/// Entries that mean nothing without another: a playlist's songs go with the playlist.
pub fn tidy(flat: &mut Flat) {
    let orphans: Vec<String> = flat
        .regs
        .keys()
        .filter(|k| {
            let p = parts(k);
            p[0] == "listed" && !key(&["list", p[1]]).is_some_and(|l| flat.regs.contains_key(&l))
        })
        .cloned()
        .collect();
    for k in orphans {
        flat.regs.shift_remove(&k);
    }
}

// -- userdata.json ----------------------------------------------------------------------------------------------------

const COUNTS: [&str; 2] = ["plays", "completions"];
const JOINED: [&str; 5] = ["best", "speed", "best_acc", "last", "top"];

pub fn userdata_mark(u: &UserData) -> Option<u64> {
    u.other.get(MARK).and_then(Value::as_u64)
}

pub fn from_userdata(u: &UserData) -> Flat {
    let mut out = Flat::default();
    let reg = |parts: &[&str], v: Value, out: &mut Flat| {
        if let Some(k) = key(parts) {
            out.regs.insert(k, v);
        }
    };
    for id in &u.favorites {
        reg(&["fav", id], json!(true), &mut out);
    }
    for (name, ids) in &u.playlists {
        reg(&["list", name], json!(true), &mut out);
        for id in ids {
            reg(&["listed", name, id], json!(true), &mut out);
        }
    }
    if let Some(Value::Array(licks)) = u.to_json().get("licks") {
        for (l, v) in u.licks.iter().zip(licks) {
            reg(&["lick", &lick_id(l)], v.clone(), &mut out);
        }
    }
    for (lesson, v) in &u.lessons {
        for (riff, p) in v.get("riffs").and_then(Value::as_object).into_iter().flatten() {
            reg(&["riff", lesson, riff], p.clone(), &mut out);
        }
    }
    if let Some(Value::Object(audio)) = u.to_json().get("song_audio") {
        for (id, v) in audio {
            reg(&["audio", id], v.clone(), &mut out);
        }
    }
    for (id, t) in &u.recent {
        if let Some(k) = key(&["recent", id]) {
            out.joins.insert(k, json!(t));
        }
    }
    for (canon, ids) in &u.aliases {
        if let Some(k) = key(&["alias", canon]) {
            out.joins.insert(k, json!(ids));
        }
    }
    for (id, recs) in &u.scores {
        for (part, r) in recs {
            let Some(r) = r.as_object() else { continue };
            for c in COUNTS {
                if let (Some(n), Some(k)) = (r.get(c).and_then(Value::as_i64), key(&[c, id, part])) {
                    out.counts.insert(k, n.max(0));
                }
            }
            let rec: Map<String, Value> = JOINED
                .iter()
                .filter_map(|j| Some((j.to_string(), r.get(*j)?.clone())))
                .collect();
            if let Some(k) = key(&["score", id, part])
                && !rec.is_empty()
            {
                out.joins.insert(k, Value::Object(rec));
            }
        }
    }
    out
}

/// The same stretch of the same part, on any device.
fn lick_id(l: &Lick) -> String {
    format!("{}|{}|{:.2}-{:.2}", l.song, l.part_key, l.start, l.end)
}

/// Write the entries into the user data (in memory: the caller saves it), leaving what isn't synced as it was.
pub fn into_userdata(flat: &Flat, mark: u64, u: &mut UserData) {
    // (read by the app's own reader, so what another device sent is checked as a file is)
    let mut favorites = Vec::new();
    let mut lists: Map<String, Value> = Map::new();
    let mut licks: Vec<Value> = Vec::new();
    let mut lessons = u.lessons.clone();
    for l in lessons.values_mut() {
        if let Some(r) = l.get_mut("riffs").and_then(Value::as_object_mut) {
            r.clear();
        }
    }
    let mut audio = Map::new();
    // (the playlists here keep their order; new ones, and new songs in them, come after, oldest first)
    for (name, _) in &u.playlists {
        if key(&["list", name]).is_some_and(|k| flat.regs.contains_key(&k)) {
            lists.insert(name.clone(), json!([]));
        }
    }
    for k in flat.regs.keys() {
        if let ["list", name] = parts(k)[..] {
            lists.entry(name).or_insert(json!([]));
        }
    }
    for (name, ids) in &mut lists {
        let mut all: Vec<&str> = Vec::new();
        let here = u.playlists.iter().find(|(n, _)| n == name).map(|x| &x.1);
        for id in here.into_iter().flatten() {
            if key(&["listed", name, id]).is_some_and(|k| flat.regs.contains_key(&k)) {
                all.push(id);
            }
        }
        for k in flat.regs.keys() {
            if let ["listed", n, id] = parts(k)[..]
                && n == name
                && !all.contains(&id)
            {
                all.push(id);
            }
        }
        *ids = json!(all);
    }
    for (k, v) in &flat.regs {
        match parts(k)[..] {
            ["fav", id] => favorites.push(id),
            ["lick", _] => licks.push(v.clone()),
            ["riff", lesson, riff] => {
                let l = lessons.entry(lesson).or_insert_with(|| json!({}));
                if !l.is_object() {
                    *l = json!({});
                }
                if !l["riffs"].is_object() {
                    l["riffs"] = json!({});
                }
                l["riffs"][riff] = v.clone();
            }
            ["audio", id] => {
                audio.insert(id.to_string(), v.clone());
            }
            _ => {}
        }
    }
    licks.sort_by(|a, b| {
        f(a, "saved")
            .unwrap_or(0.0)
            .total_cmp(&f(b, "saved").unwrap_or(0.0))
    });
    let mut scores: BTreeMap<String, Map<String, Value>> = u.scores.clone();
    let mut recent = Map::new();
    let mut aliases = Map::new();
    let mut rec = |id: &str, part: &str, k: &str, v: Value| {
        let r = scores
            .entry(id.to_string())
            .or_default()
            .entry(part)
            .or_insert_with(|| json!({}));
        if !r.is_object() {
            *r = json!({});
        }
        r[k] = v;
    };
    for (k, n) in &flat.counts {
        if let [c, id, part] = parts(k)[..]
            && COUNTS.contains(&c)
        {
            rec(id, part, c, json!(n));
        }
    }
    for (k, v) in &flat.joins {
        match parts(k)[..] {
            ["recent", id] => {
                recent.insert(id.to_string(), v.clone());
            }
            ["alias", canon] => {
                aliases.insert(canon.to_string(), v.clone());
            }
            ["score", id, part] => {
                for j in JOINED {
                    if let Some(x) = v.get(j) {
                        rec(id, part, j, x.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let doc = json!({"favorites": favorites, "playlists": lists, "licks": licks, "lessons": lessons,
        "song_audio": audio, "scores": scores, "recent": recent, "aliases": aliases});
    let read = UserData::from_json(doc.as_object().cloned().unwrap_or_default());
    u.favorites = read.favorites;
    u.playlists = read.playlists;
    u.licks = read.licks;
    u.lessons = read.lessons;
    u.song_audio = read.song_audio;
    u.scores = read.scores;
    u.recent = read.recent;
    u.aliases = read.aliases;
    u.other.insert(MARK.into(), json!(mark));
}

// -- progress.json ----------------------------------------------------------------------------------------------------

/// progress.json's two objects beside the songs' bests: the kept levels and the loops' speeds.
const DD: &str = "dd";
const LOOPS: &str = "loops";

pub fn progress_mark(m: &Map<String, Value>) -> Option<u64> {
    // (an object, as the reader's own: it takes arrays for songs)
    m.get(MARK)?.get("mark")?.as_u64()
}

fn best_key(kind: &str, song: &str, b: &Value) -> Option<String> {
    let (s, l) = (f(b, "speed")? as u32, f(b, "level")? as u32);
    key(&[kind, song, &s.to_string(), &l.to_string()])
}

pub fn from_progress(m: &Map<String, Value>) -> Flat {
    let mut out = Flat::default();
    for (song, v) in m {
        for b in v.as_array().into_iter().flatten() {
            if let (Some(k), Some(r)) = (best_key("best", song, b), best_key("runs", song, b)) {
                out.counts
                    .insert(r, b.get("runs").and_then(Value::as_i64).unwrap_or(1).max(1));
                out.joins.insert(
                    k,
                    json!({"acc": b.get("acc"), "score": b.get("score"), "at": b.get("at")}),
                );
            }
        }
    }
    for (song, v) in m.get(DD).and_then(Value::as_object).into_iter().flatten() {
        if let Some(k) = key(&["dd", song]).filter(|_| v.is_object()) {
            out.joins.insert(k, v.clone());
        }
    }
    for (song, loops) in m.get(LOOPS).and_then(Value::as_object).into_iter().flatten() {
        for (range, v) in loops.as_object().into_iter().flatten() {
            if let Some(k) = key(&["loop", song, range]).filter(|_| v.is_object()) {
                out.joins.insert(k, v.clone());
            }
        }
    }
    out
}

pub fn into_progress(flat: &Flat, mark: u64, m: &mut Map<String, Value>) {
    let mut bests: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let mut dd = Map::new();
    let mut loops: Map<String, Value> = Map::new();
    for (k, v) in &flat.joins {
        match parts(k)[..] {
            ["best", song, speed, level] => {
                let (Ok(s), Ok(l)) = (speed.parse::<u32>(), level.parse::<u32>()) else {
                    continue;
                };
                let runs = key(&["runs", song, speed, level])
                    .and_then(|r| flat.counts.get(&r).copied())
                    .unwrap_or(1)
                    .max(1);
                bests
                    .entry(song)
                    .or_default()
                    .push(json!({"speed": s, "level": l, "acc": v["acc"],
                    "score": v["score"], "at": v["at"], "runs": runs}));
            }
            ["dd", song] => {
                dd.insert(song.to_string(), v.clone());
            }
            ["loop", song, range] => {
                let l = loops.entry(song).or_insert_with(|| json!({}));
                l[range] = v.clone();
            }
            _ => {}
        }
    }
    for (song, v) in bests {
        m.insert(song.to_string(), Value::Array(v));
    }
    for (k, v) in [(DD, dd), (LOOPS, loops)] {
        if !v.is_empty() {
            m.insert(k.into(), Value::Object(v));
        }
    }
    m.insert(MARK.into(), json!({"mark": mark}));
}

// -- config.json ------------------------------------------------------------------------------------------------------

pub fn config_mark(c: &Config) -> Option<u64> {
    c.get(MARK).and_then(Value::as_u64)
}

pub fn from_config(c: &Config) -> Flat {
    let mut out = Flat::default();
    for k in SETTINGS {
        if let Some(v) = c.get(k).filter(|v| !v.is_null()) {
            out.regs.insert(k.to_string(), v.clone());
        }
    }
    out
}

pub fn into_config(flat: &Flat, mark: u64, c: &mut Config) {
    for k in SETTINGS {
        match flat.regs.get(*k) {
            Some(v) => c.set(k, v.clone()),
            None => {
                c.remove(k);
            }
        }
    }
    c.set(MARK, mark);
}

/// A document another device sent with only what this kind of file may hold (settings: the listed keys alone, so no
/// device can change another's folders or devices).
pub fn only_settings(d: &mut Doc) {
    d.regs.retain(|k, _| SETTINGS.contains(&k.as_str()));
    d.counts.clear();
    d.joins.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn userdata(text: &str) -> UserData {
        UserData::from_json(serde_json::from_str(text).unwrap())
    }

    const FULL: &str = r#"{"favorites": ["a.psarc|"], "playlists": {"Gig": ["z.psarc|", "a.psarc|"], "Empty": []},
        "scores": {"a.psarc|": {"lead": {"plays": 4, "completions": 2, "best": 900, "speed": 1.0, "best_acc": 0.91,
        "last": 1765000000.123456, "top": [{"score": 900, "acc": 0.91, "speed": 1.0, "at": 1765000000.123456}]}}},
        "recent": {"a.psarc|": 1765000000.987654}, "aliases": {"x|y": ["a.psarc|", "b.feedpak|"]},
        "licks": [{"song": "a.psarc|", "canonical": "x|y", "part": "Lead", "part_key": "l", "start": 1.5, "end": 3.0,
        "title": "Y", "artist": "X", "tuning": "E", "sections": ["Verse"], "name": "n", "saved": 5.0}],
        "song_audio": {"a.psarc|": {"pitch": -2}}, "mine": 7}"#;

    #[test]
    fn userdata_there_and_back_is_the_same() {
        let u = userdata(FULL);
        let flat = from_userdata(&u);
        let mut v = UserData::default();
        into_userdata(&flat, 3, &mut v);
        assert_eq!(from_userdata(&v), flat);
        assert_eq!(v.playlists, u.playlists);
        assert_eq!((&v.scores, &v.licks, &v.recent), (&u.scores, &u.licks, &u.recent));
        assert_eq!(userdata_mark(&v), Some(3));
        // (what isn't synced stays, on the device it's on)
        let mut w = u.clone();
        into_userdata(&flat, 3, &mut w);
        assert_eq!(w.other["mine"], json!(7));
        assert!(!v.other.contains_key("mine"));
    }

    #[test]
    fn scores_joined_keep_the_best_three_of_both() {
        let run = |s: i64, at: f64| json!({"score": s, "acc": 0.5, "speed": 1.0, "at": at});
        let a = json!({"best": 90, "speed": 1.0, "best_acc": 0.8, "last": 5.0, "top": [run(90, 1.0), run(50, 2.0)]});
        let b = json!({"best": 95, "speed": 0.8, "best_acc": 0.7, "last": 9.0, "top": [run(95, 3.0), run(60, 4.0)]});
        let k = "score\u{1f}s\u{1f}lead";
        let j = join(k, &a, &b);
        assert_eq!(j, join(k, &b, &a));
        assert_eq!(j, join(k, &j, &a));
        assert_eq!(j["top"], json!([run(95, 3.0), run(90, 1.0), run(60, 4.0)]));
        assert_eq!(
            (&j["best"], &j["speed"], &j["last"]),
            (&json!(95), &json!(0.8), &json!(9.0))
        );
        assert_eq!(j["best_acc"], json!(0.8));
    }

    #[test]
    fn progress_there_and_back_is_the_same() {
        let m: Map<String, Value> = serde_json::from_str(
            r#"{"a|Lead": [{"speed": 80, "level": 100, "acc": 0.9, "score": 5, "at": 10.0, "runs": 3}],
                "dd": {"a|Lead": {"tops": [1], "levels": [1], "level": 0.5, "at": 9.0}},
                "loops": {"a|Lead": {"10-20": {"speed": 0.8, "from": 0.6, "at": 9.0}}}}"#,
        )
        .unwrap();
        let flat = from_progress(&m);
        let mut n = Map::new();
        into_progress(&flat, 1, &mut n);
        assert_eq!(progress_mark(&n), Some(1));
        assert_eq!(from_progress(&n), flat);
        n.shift_remove(MARK);
        assert_eq!(n, m);
    }

    #[test]
    fn only_listed_settings_leave_or_arrive() {
        let mut c = Config::default();
        c.set("theme", "daylight");
        c.set("library_dirs", json!(["/home/me/songs"]));
        c.set("audio", json!({"input": "x"}));
        let flat = from_config(&c);
        assert_eq!(flat.regs.len(), 1);
        let mut evil = Flat::default();
        evil.regs.insert("library_dirs".into(), json!(["/"]));
        evil.regs.insert("theme".into(), json!("graphite"));
        into_config(&evil, 1, &mut c);
        assert_eq!(c.get("library_dirs"), Some(&json!(["/home/me/songs"])));
        assert_eq!(c.str("theme", ""), "graphite");
    }
}
