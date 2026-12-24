//! The converter's Guitar tabs page: a printed tab (PDF, PNG or JPG) becomes a Guitar Pro .gp file next to it and a
//! .feedpak in quickRS's song folder. The reading is done by tools/tab2gp, a Python program shipped in a `tab2gp`
//! folder beside this one; this page runs it on each tab and shows what it says.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align2, Rect, pos2, vec2};
use qrs_ui::paint::{self, Fill};
use qrs_ui::text;
use qrs_ui::theme::t;
use qrs_ui::widgets::{self, ButtonStyle};

use crate::{caption, exe_dir, line, open_folder, para};

const TAB_FILES: [&str; 4] = ["pdf", "png", "jpg", "jpeg"];
const SONG_FILES: [&str; 2] = ["psarc", "feedpak"];

#[derive(Default)]
struct Work {
    done: usize,
    made: usize,
    failed: usize,
    finished: bool,
    log: Vec<(String, bool)>,
}

pub struct Tabs {
    tool: Option<PathBuf>,
    files: Vec<PathBuf>,
    song: String,
    replace: bool,
    running: bool,
    stop: Arc<AtomicBool>,
    work: Arc<Mutex<Work>>,
}

/// tab2gp.py: $QRS_TAB2GP, beside this program, or in the source tree (a build run from target/).
fn find_tool() -> Option<PathBuf> {
    let exe = exe_dir();
    let mut at: Vec<PathBuf> = std::env::var_os("QRS_TAB2GP")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    at.push(exe.join("tab2gp/tab2gp.py"));
    at.extend(
        exe.ancestors()
            .skip(1)
            .take(3)
            .map(|d| d.join("tools/tab2gp/tab2gp.py")),
    );
    at.into_iter().find(|p| p.is_file())
}

fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.contains(&e.to_lowercase().as_str()))
}

/// tab2gp's arguments for one tab.
fn arguments(file: &Path, song: &str, replace: bool) -> Vec<std::ffi::OsString> {
    let mut a = Vec::new();
    if replace {
        a.push("--force".into());
    }
    let song = song.trim().trim_matches('"');
    if !song.is_empty() {
        a.push("--song".into());
        a.push(song.into());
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
    song: &str,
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
    // the quickrs-cli that came with this program reads the songs and plays the synth guitar
    let cli = exe_dir().join(if cfg!(windows) {
        "quickrs-cli.exe"
    } else {
        "quickrs-cli"
    });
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
    pub fn new() -> Tabs {
        Tabs {
            tool: find_tool(),
            files: Vec::new(),
            song: String::new(),
            replace: false,
            running: false,
            stop: Arc::new(AtomicBool::new(false)),
            work: Arc::new(Mutex::new(Work::default())),
        }
    }

    pub fn busy(&self) -> bool {
        self.running
    }

    /// Takes the tabs among `files`; whether there were any.
    pub fn add(&mut self, files: &[PathBuf]) -> bool {
        let tabs: Vec<PathBuf> = files.iter().filter(|f| has_ext(f, &TAB_FILES)).cloned().collect();
        if tabs.is_empty() || self.running {
            return false;
        }
        self.files = tabs;
        *self.work.lock().unwrap_or_else(|e| e.into_inner()) = Work::default();
        true
    }

    pub fn start(&mut self, ctx: &egui::Context) {
        let Some(tool) = self.tool.clone() else { return };
        *self.work.lock().unwrap_or_else(|e| e.into_inner()) = Work::default();
        self.stop.store(false, Ordering::Relaxed);
        self.running = true;
        // one recording belongs to one tab
        let song = if self.files.len() == 1 {
            self.song.clone()
        } else {
            String::new()
        };
        let (files, replace, stop, work, ctx) = (
            self.files.clone(),
            self.replace,
            self.stop.clone(),
            self.work.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let say = |s: String, ok: bool| {
                work.lock().unwrap_or_else(|e| e.into_inner()).log.push((s, ok));
                ctx.request_repaint();
            };
            for f in &files {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let ok = run_one(&tool, f, &song, replace, &stop, &say);
                let mut w = work.lock().unwrap_or_else(|e| e.into_inner());
                w.done += 1;
                if ok {
                    w.made += 1;
                } else {
                    w.failed += 1;
                }
            }
            work.lock().unwrap_or_else(|e| e.into_inner()).finished = true;
            ctx.request_repaint();
        });
    }

    /// The page, from `y` down to `bottom`.
    pub fn ui(&mut self, ui: &mut egui::Ui, x0: f32, w: f32, mut y: f32, bottom: f32) {
        let th = t();
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        text::draw(
            &p,
            "Make songs from guitar tabs",
            pos2(x0, y),
            Align2::LEFT_TOP,
            text::Style::new(26.0, 800, th.text),
            None,
        );
        y += 40.0;
        y = para(
            &p,
            "Reads a printed tab, such as an Ultimate Guitar page saved as a PDF, and makes a Guitar Pro file next to it \
             and a song in quickRS's folder, with chord shapes over the tab. The PDF is only read. Bars it isn't sure \
             of are listed below, so you can check them.",
            pos2(x0, y),
            14.0,
            th.text_2,
            w,
        ) + 16.0;
        if self.tool.is_none() {
            para(
                &p,
                "The tab reader is missing: the tab2gp folder should be next to this program.",
                pos2(x0, y),
                14.0,
                th.miss,
                w,
            );
            return;
        }

        caption(&p, "1  Your tab (.pdf, .png or .jpg)", pos2(x0, y));
        y += 22.0;
        let shown = match self.files.as_slice() {
            [] => "choose a tab, or drop it on this window".to_string(),
            [f] => f.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            [f, rest @ ..] => format!(
                "{} and {} more",
                f.file_name().unwrap_or_default().to_string_lossy(),
                rest.len()
            ),
        };
        if row(ui, &p, x0, y, w, &shown, !self.files.is_empty(), "tab-file")
            && !self.running
            && let Some(f) = rfd::FileDialog::new()
                .set_title("Your guitar tabs")
                .add_filter("Tabs", &TAB_FILES)
                .pick_files()
        {
            self.add(&f);
        }
        y += 52.0;

        caption(&p, "2  The recording (optional)", pos2(x0, y));
        y += 22.0;
        let many = self.files.len() > 1;
        let shown = if many {
            "looked up by title for each tab".to_string()
        } else if self.song.is_empty() {
            "a .psarc or .feedpak of the same song; looked up by title if left empty".to_string()
        } else {
            Path::new(&self.song)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        if row(
            ui,
            &p,
            x0,
            y,
            w,
            &shown,
            !self.song.is_empty() && !many,
            "tab-song",
        ) && !self.running
            && !many
        {
            // (cancelling the dialog empties it again)
            self.song = rfd::FileDialog::new()
                .set_title("The same song for quickRS")
                .add_filter("Songs", &SONG_FILES)
                .pick_file()
                .map(|f| f.display().to_string())
                .unwrap_or_default();
        }
        y += 44.0;
        line(
            &p,
            "With no recording, a synth guitar plays the tab over a click.",
            pos2(x0, y),
            12.0,
            500,
            th.caption,
            w,
        );
        y += 28.0;

        let sw = Rect::from_min_size(pos2(x0, y), widgets::switch_size("sm"));
        if widgets::switch(ui, sw, "tab-replace", self.replace).clicked() && !self.running {
            self.replace = !self.replace;
        }
        line(
            &p,
            "Replace the files made from these tabs before",
            pos2(sw.max.x + 14.0, y + 5.0),
            14.0,
            600,
            th.text_2,
            w - 80.0,
        );
        y += 44.0;

        let (done, made, failed, finished) = {
            let k = self.work.lock().unwrap_or_else(|e| e.into_inner());
            (k.done, k.made, k.failed, k.finished)
        };
        if finished {
            self.running = false;
        }
        let cr = Rect::from_min_size(pos2(x0, y), vec2(200.0, 46.0));
        if self.running {
            if widgets::button(ui, cr, "tab-stop", "Stop", "", ButtonStyle::default().size(15.0)).clicked() {
                self.stop.store(true, Ordering::Relaxed);
            }
        } else {
            let can = !self.files.is_empty();
            let st = ButtonStyle {
                enabled: can,
                ..ButtonStyle::primary().size(15.0)
            };
            if widgets::button(ui, cr, "tab-go", "Make the song", "", st).clicked() && can {
                self.start(&ctx);
            }
        }
        let status = if self.running {
            format!(
                "Reading tab {} of {}…",
                (done + 1).min(self.files.len()),
                self.files.len()
            )
        } else if finished && self.stop.load(Ordering::Relaxed) {
            "Stopped".into()
        } else if finished {
            format!("Done: {made} made, {failed} failed")
        } else if self.files.is_empty() {
            "Choose a tab (1)".into()
        } else {
            "Ready".into()
        };
        line(
            &p,
            &status,
            pos2(cr.max.x + 22.0, y + 14.0),
            14.0,
            700,
            th.text,
            w - 380.0,
        );
        if finished && made > 0 {
            let or = Rect::from_min_size(pos2(x0 + w - 150.0, y + 5.0), vec2(150.0, 36.0));
            if widgets::button(ui, or, "tab-open", "Open the folder", "", ButtonStyle::default()).clicked()
                && let Some(d) = self.files.first().and_then(|f| f.parent())
            {
                open_folder(d);
            }
        }
        y += 62.0;

        // what tab2gp says; warnings in red
        let lr = Rect::from_min_max(pos2(x0, y), pos2(x0 + w, bottom));
        if lr.height() <= 60.0 {
            return;
        }
        paint::display(&p, lr, Some(16.0), 3.0);
        let work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        if work.log.is_empty() {
            line(
                &p,
                "What was read, and the bars to check, show here.",
                pos2(lr.min.x + 18.0, lr.min.y + 14.0),
                13.0,
                500,
                th.caption,
                w - 36.0,
            );
            return;
        }
        let inner = lr.shrink2(vec2(18.0, 10.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        egui::ScrollArea::vertical()
            .id_salt("tab-log")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(&mut child, |ui| {
                for (s, ok) in &work.log {
                    let c = if *ok { th.text_2 } else { th.miss };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(s.trim_end())
                                .font(egui::FontId::new(13.0, text::family(500)))
                                .color(c),
                        )
                        .wrap(),
                    );
                }
            });
    }
}

/// A sunken line showing what's chosen, and its Browse key; whether the key was pressed.
fn row(ui: &egui::Ui, p: &egui::Painter, x0: f32, y: f32, w: f32, shown: &str, set: bool, id: &str) -> bool {
    let th = t();
    let fr = Rect::from_min_size(pos2(x0, y), vec2(w - 130.0, 40.0));
    paint::inset(p, fr, Some(12.0), 3.0, Fill::Base);
    line(
        p,
        shown,
        pos2(fr.min.x + 14.0, fr.min.y + 11.0),
        14.0,
        500,
        if set { th.text } else { th.caption },
        fr.width() - 28.0,
    );
    let br = Rect::from_min_size(pos2(fr.max.x + 14.0, y + 2.0), vec2(116.0, 36.0));
    widgets::button(ui, br, id, "Browse…", "", ButtonStyle::default()).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_tab2gp_is_asked() {
        let f = Path::new("/t/-odd name.pdf");
        assert_eq!(arguments(f, "", false), ["--", "/t/-odd name.pdf"]);
        assert_eq!(
            arguments(f, " \"/s/a b.psarc\" ", true),
            ["--force", "--song", "/s/a b.psarc", "--", "/t/-odd name.pdf"]
        );
    }

    #[test]
    fn only_tabs_are_taken_and_warnings_stand_out() {
        let mut k = Tabs::new();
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
}
