//! Sharing a song out of quickRS (the part picker's "Share this song"). On Android, the system's share sheet: a copy
//! goes in Download/quickRS (an app's own folder can't be read by another app), and the sheet sends that on. On a
//! computer, the song's file shown in its folder, to attach, copy or drag from there.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use qrs_library::config;

use crate::state::AppState;

/// A share under way: what to say when it's done.
pub type Sharing = Option<Receiver<Result<String, String>>>;

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The file to share for a song at `path`, or why there's none. `theirs`: the game's own songs folders.
fn file_of(path: &Path, theirs: impl Fn(&Path) -> bool) -> Result<PathBuf, &'static str> {
    if path.ancestors().skip(1).any(theirs) {
        return Err("This is one of the game's own songs, so quickRS doesn't share it");
    }
    if path.is_dir() {
        return Err("This song is a folder, not one file: zip it first to share it");
    }
    if !path.is_file() {
        return Err("The song's file isn't there any more");
    }
    Ok(path.to_path_buf())
}

impl AppState {
    /// Share the song playing for row `g`.
    pub fn share_song(&mut self, g: usize) {
        if self.share.is_some() {
            return;
        }
        let path = PathBuf::from(&self.song(g).path);
        let file = match file_of(&path, config::is_rs_dlc) {
            Ok(f) => f,
            Err(why) => return self.say(why),
        };
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        let spawned = std::thread::Builder::new().name("share".into()).spawn(move || {
            let _ = tx.send(send(&file));
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.share = Some(rx);
        }
    }

    /// Once a frame: how a share went, said.
    pub(crate) fn share_step(&mut self) {
        let Some(rx) = &self.share else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {}
            Ok(Ok(words)) => self.say(words),
            Ok(Err(why)) => self.say_error(format!("Couldn't share it: {why}")),
        }
        self.share = None;
    }
}

#[cfg(target_os = "android")]
fn send(file: &Path) -> Result<String, String> {
    crate::android::share_file(file, &name(file))?;
    Ok("A copy is in Download, in the quickRS folder".into())
}

#[cfg(not(target_os = "android"))]
fn send(file: &Path) -> Result<String, String> {
    let words = format!("The song's file, in its folder: {}", name(file));
    if crate::drive::on() {
        return Ok(words);
    }
    // (the file managers that can show a file selected: Files, Dolphin, Nemo; else its folder)
    #[cfg(target_os = "linux")]
    if show_selected(file).is_ok() {
        return Ok(words);
    }
    crate::recording::reveal(file);
    Ok(words)
}

/// The desktop's file manager opened on the file, selected (org.freedesktop.FileManager1).
#[cfg(target_os = "linux")]
fn show_selected(file: &Path) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let uri = file_uri(&std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf()));
    bus.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![uri], ""),
    )?;
    Ok(())
}

/// `file:///...`, everything but the plain characters percent-encoded.
#[cfg(target_os = "linux")]
fn file_uri(p: &Path) -> String {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            let _ = write!(s, "%{b:02X}");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_song_files_are_shared_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (mine, game) = (dir.path().join("mine"), dir.path().join("game"));
        for d in [&mine.join("pack.feedpak"), &game.join("sub")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let song = mine.join("a.feedpak");
        let theirs = game.join("sub").join("b.psarc");
        for f in [&song, &theirs] {
            std::fs::write(f, "x").unwrap();
        }
        let is_game = |d: &Path| d.ends_with("game");
        assert_eq!(file_of(&song, is_game), Ok(song.clone()));
        assert!(file_of(&theirs, is_game).unwrap_err().contains("game's own"));
        assert!(
            file_of(&mine.join("pack.feedpak"), is_game)
                .unwrap_err()
                .contains("folder")
        );
        assert!(file_of(&mine.join("gone.feedpak"), is_game).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_uri_is_encoded() {
        assert_eq!(
            file_uri(Path::new("/home/me/My Songs/50% é.feedpak")),
            "file:///home/me/My%20Songs/50%25%20%C3%A9.feedpak"
        );
    }
}
