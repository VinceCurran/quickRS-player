//! Settings › Library's GUITAR TABS: songs from printed tabs, as a card folded under the converter. The tab, the
//! recording to line it up with (optional), Make the song / Stop, and what the reader said, with the bars to check in
//! red. The job itself is `crate::tabsong`, held by the state so it carries on with Settings closed.

use std::path::Path;

use eframe::egui;
use egui::{Align2, Rect, Ui, pos2, vec2};
use qrs_ui::paint;
use qrs_ui::text::{self, Style};
use qrs_ui::theme::t;
use qrs_ui::units::px;
use qrs_ui::widgets::{self, ButtonStyle};

use super::{SettingsView, centre_y, line_h, snap};
use crate::state::AppState;

const WHAT: &str = if ANDROID {
    "Reads a printed tab, such as an Ultimate Guitar page saved as a PDF, and makes a song of it with chord shapes over \
     the tab. You can also share the PDF to quickRS from another app. Bars it isn't sure of are listed below, so you \
     can check them."
} else {
    "Reads a printed tab, such as an Ultimate Guitar page saved as a PDF, and makes a song of it in your song folder, \
     with chord shapes over the tab, and a Guitar Pro file next to the PDF. The PDF is only read. Dropping it on the \
     window does the same. Bars it isn't sure of are listed below, so you can check them."
};
const ANDROID: bool = cfg!(target_os = "android");
/// The lines kept in view (the last ones).
const LINES: usize = 40;

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl SettingsView {
    /// The fold, and the card under it while it's open.
    pub(super) fn draw_tabs_fold(&mut self, ui: &mut Ui, st: &mut AppState, x: f32, y: f32, body: Rect) -> f32 {
        let w = snap(body.width().min(760.0));
        let (h, open) = self.fold(
            ui,
            x,
            y,
            w,
            "tabs",
            "Make songs from guitar tabs",
            "a printed tab (PDF or picture) as a song to play",
        );
        self.anchor("tabs", y, body);
        if !open {
            return y + h;
        }
        self.draw_tabs(ui, st, Rect::from_min_size(pos2(x, y + h + px(12.0)), body.size()))
    }

    fn draw_tabs(&mut self, ui: &mut Ui, st: &mut AppState, body: Rect) -> f32 {
        let th = t();
        let p = ui.painter().clone();
        let ctx = ui.ctx().clone();
        let pad = px(22.0);
        let wd_all = snap(body.width().min(760.0));
        let wd = wd_all - 2.0 * pad;
        let (l13, l12) = (line_h(&ctx, 13.0), line_h(&ctx, 12.0));
        let running = st.tabs.running();
        let many = st.tabs.files.len() > 1;
        let work = st.tabs.work();
        let cs = Style::new(13.0, 500, th.text_2);
        let what = text::wrap(&ctx, WHAT, cs, wd);
        // what the reader said: long lines wrapped, the last ones kept
        let mut said: Vec<(String, bool)> = Vec::new();
        for (s, ok) in &work.log {
            for l in text::wrap(&ctx, s.trim_end(), Style::new(12.0, 500, th.text_2), wd) {
                said.push((l, *ok));
            }
        }
        let cut = said.len().saturating_sub(LINES);
        let said = &said[cut..];
        let row_h = l13 + px(6.0) + px(52.0) + px(14.0);
        let n_rows = if ANDROID { 1 } else { 2 };
        let sw_h = Self::h_switch("sm", true);
        let card_h = pad
            + Self::h_heading(&ctx)
            + what.len() as f32 * (l13 + px(2.0))
            + px(18.0)
            + n_rows as f32 * row_h
            + sw_h
            + px(14.0)
            + px(46.0)
            + px(14.0)
            + said.len().max(1) as f32 * (l12 + px(4.0))
            + pad;
        let card = Rect::from_min_size(body.min, vec2(wd_all, card_h));
        paint::card(&p, card, 24.0, false);
        let x = card.min.x + pad;
        let mut y = self.heading(
            &p,
            "GUITAR TABS",
            x,
            card.min.y + pad,
            Some(card.max.x - pad),
            "",
            "",
        );
        for l in &what {
            text::draw(&p, l, pos2(x, y), Align2::LEFT_TOP, cs, None);
            y += l13 + px(2.0);
        }
        y += px(18.0);
        let tab = match st.tabs.files.as_slice() {
            [] => "No tab chosen yet".to_string(),
            [f] => name(f),
            [f, rest @ ..] => format!("{} and {} more", name(f), rest.len()),
        };
        let song = match &st.tabs.song {
            _ if many => "Looked up by title for each tab".to_string(),
            None => "Looked up by title in your song folder".to_string(),
            Some(s) => name(s),
        };
        // (Android's picker gives no recording to go with a tab)
        let mut rows: Vec<(&str, String, &str, Vec<(&str, &str, bool)>)> = vec![
            (
                "Tab",
                tab,
                ".pdf, .png or .jpg",
                vec![("Choose\u{2026}", "tabs:files", true)],
            ),
            (
                "Recording (optional)",
                song,
                "a .psarc or .feedpak of the same song; with none, a synth guitar plays over a click",
                vec![
                    ("Choose\u{2026}", "tabs:song", !many),
                    ("Clear", "tabs:nosong", st.tabs.song.is_some()),
                ],
            ),
        ];
        rows.truncate(n_rows);
        for (label, line, sub, buttons) in rows {
            let ls = Style::new(13.0, 700, th.text);
            text::draw(&p, label, pos2(x, y), Align2::LEFT_TOP, ls, None);
            y += l13 + px(6.0);
            let bx = Rect::from_min_size(pos2(x, y), vec2(wd, px(52.0)));
            paint::display(&p, bx, Some(14.0), 4.0);
            let mut right = bx.max.x - px(10.0);
            for (b, act, enabled) in buttons.into_iter().rev() {
                let w = widgets::button_width(&ctx, b, "", 12.0, false);
                let r = Rect::from_min_size(pos2(right - w, centre_y(bx) - px(15.0)), vec2(w, px(30.0)));
                right = r.min.x - px(8.0);
                let style = ButtonStyle {
                    size: 12.0,
                    r: Some(10.0),
                    enabled: enabled && !running,
                    ..Default::default()
                };
                self.button(ui, r, b, "", act, style);
            }
            let left = bx.min.x + px(14.0);
            let tw = Some(right - px(4.0) - left);
            for (s, dy, style) in [
                (line.as_str(), -8.0, Style::new(13.0, 600, th.text)),
                (sub, 10.0, Style::new(11.0, 500, th.caption)),
            ] {
                let at = pos2(left, centre_y(bx) + px(dy));
                text::draw(&p, s, at, Align2::LEFT_CENTER, style, tw);
            }
            y = bx.max.y + px(14.0);
        }
        y += self.switch_row(
            ui,
            x,
            y,
            wd,
            "Make it again if it was made before",
            "off: a song already there is left alone",
            st.tabs.replace,
            "tabs:replace",
            "sm",
            "",
            600,
        );
        y += px(14.0);
        let bw = widgets::button_width(&ctx, "Make the song", "", 14.0, false).max(px(130.0));
        let go = Rect::from_min_size(pos2(x, y), vec2(bw, px(46.0)));
        let ready = !st.tabs.files.is_empty();
        self.button(
            ui,
            go,
            if running { "Stop" } else { "Make the song" },
            "",
            if running { "tabs:stop" } else { "tabs:start" },
            ButtonStyle {
                size: 14.0,
                r: Some(14.0),
                primary: !running && ready,
                enabled: running || ready,
                ..Default::default()
            },
        );
        let (line, col) = if running {
            let n = st.tabs.files.len();
            (
                format!("Reading tab {} of {n}\u{2026}", (work.done + 1).min(n)),
                th.text,
            )
        } else if work.finished && st.tabs.stopped() {
            ("Stopped".into(), th.text)
        } else if work.finished {
            (
                format!("Done: {} made, {} failed", work.songs.len(), work.failed),
                if work.failed > 0 { th.miss } else { th.hit },
            )
        } else if ready {
            ("Ready".into(), th.text)
        } else {
            ("Choose a tab".into(), th.caption)
        };
        let sx = go.max.x + px(16.0);
        let mut end = x + wd;
        if work.finished && !work.songs.is_empty() && !running && !ANDROID {
            let w = widgets::button_width(&ctx, "Open the folder", "", 12.0, false);
            let r = Rect::from_min_size(pos2(end - w, centre_y(go) - px(15.0)), vec2(w, px(30.0)));
            end = r.min.x - px(8.0);
            let style = ButtonStyle {
                size: 12.0,
                r: Some(10.0),
                ..Default::default()
            };
            self.button(ui, r, "Open the folder", "", "tabs:open", style);
        }
        text::draw(
            &p,
            &line,
            pos2(sx, centre_y(go)),
            Align2::LEFT_CENTER,
            Style::new(14.0, 700, col),
            Some(end - sx),
        );
        y = go.max.y + px(14.0);
        if said.is_empty() {
            text::draw(
                &p,
                "What was read, and the bars to check, show here.",
                pos2(x, y),
                Align2::LEFT_TOP,
                Style::new(12.0, 500, th.caption),
                Some(wd),
            );
        }
        for (l, ok) in said {
            let style = Style::new(12.0, 500, if *ok { th.text_2 } else { th.miss });
            text::draw(&p, l, pos2(x, y), Align2::LEFT_TOP, style, Some(wd));
            y += l12 + px(4.0);
        }
        card.max.y
    }

    /// The card's buttons.
    pub(super) fn tabs_act(&mut self, st: &mut AppState, arg: &str) {
        match arg {
            // (what's picked on Android arrives later, and is read at once)
            #[cfg(target_os = "android")]
            "files" => {
                if let Err(e) = crate::android::pick_files() {
                    self.say(e);
                }
            }
            #[cfg(not(target_os = "android"))]
            "files" => {
                let f = crate::dialogs::pick_tabs();
                if !st.tabs.add(&f) && crate::dialogs::unavailable() {
                    self.say(crate::dialogs::NO_PICKER_FILE);
                }
            }
            #[cfg(not(target_os = "android"))]
            "song" => {
                if let Some(f) = crate::dialogs::pick_song() {
                    st.tabs.song = Some(f);
                } else if crate::dialogs::unavailable() {
                    self.say(crate::dialogs::NO_PICKER_FILE);
                }
            }
            "nosong" => st.tabs.song = None,
            "replace" => st.tabs.replace = !st.tabs.replace,
            "start" => {
                if let Err(e) = st.make_tab_songs() {
                    self.say(e);
                }
            }
            "stop" => {
                st.tabs.stop();
                self.say("Stopping");
            }
            "open" => {
                if let Some(d) = st.tabs.work().songs.first().and_then(|f| f.parent()) {
                    crate::recording::open_dir(d);
                }
            }
            _ => {}
        }
    }
}
