//! Sync between a player's own devices (Linux, Windows, macOS, Android), directly over the home network: songs,
//! scores and settings, each optional. No account and no server: two devices are paired once with a code shown on one
//! of them, and from then on they find each other whenever quickRS is open on both.
//!
//! - `doc`: what both sides agree on. Scores and settings are merged entry by entry, never file by file, so what was
//!   played on both devices while they were apart is all kept.
//! - `map`: userdata.json, progress.json and config.json as those entries, and back.
//! - `songs`: the song files shared, told apart by what's in them; a file received is checked before it's put in place.
//! - `link`: the pairing and the encrypted connection. `find`: finding the other devices on the network.
//! - `service`: the threads that do it, and what the app shows (`Status`).
//!
//! A song deleted here is never deleted on the other devices (and isn't fetched again here); a song file replaced by
//! a newer one is kept in `<data>/sync/replaced`.

pub mod doc;
pub mod find;
pub mod link;
pub mod map;
pub mod service;
pub mod songs;

pub use service::{Host, Part, Places, Service, State, Status, What};

/// Random bytes from the system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the system's random numbers");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Milliseconds since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
