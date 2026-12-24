//! Settings › Sync: quickRS on your other devices, over the home Wi-Fi. Its switch and how it's going, your devices
//! and pairing a new one (a code shown on one, entered on the other), and what's synced. The work itself is
//! `crate::sync` and the `qrs-sync` crate.
//!
//! The code is entered on keys drawn here, as well as typed: a tablet's keyboard can't be counted on.

use std::net::Ipv4Addr;
use std::time::Instant;

use eframe::egui;
use egui::{Align2, Key, Rect, Ui, pos2, vec2};
use qrs_sync::service::{Peer, State, Status};
use qrs_ui::paint;
use qrs_ui::text::{self, Style};
use qrs_ui::theme::t;
use qrs_ui::units::px;
use qrs_ui::widgets::{self, ButtonStyle};

use super::{Confirm, SettingsView, caption_lines, centre_x, centre_y, line_h, snap};
use crate::state::AppState;
use crate::sync;

const DIGITS: usize = 6;

/// Pairing with a device that shows a code: what's been entered.
#[derive(Default)]
pub(super) struct Entry {
    code: String,
    /// The address typed, for a device that isn't found by itself.
    addr: String,
    /// The keys go to the address.
    on_addr: bool,
    /// The device picked in the list (the first one until then).
    pick: usize,
    /// Pairing was asked for: how it went is still to be told.
    sent: bool,
}

impl Entry {
    fn press(&mut self, k: char) {
        let (field, room) = if self.on_addr {
            (&mut self.addr, 15)
        } else {
            (&mut self.code, DIGITS)
        };
        match k {
            '<' => {
                field.pop();
            }
            '0'..='9' if field.len() < room => field.push(k),
            '.' if self.on_addr && field.len() < room => field.push(k),
            _ => {}
        }
    }

    fn address(&self) -> Option<Ipv4Addr> {
        self.addr.parse().ok()
    }
}

/// How long ago (`at`: ms since 1970), in words.
fn ago(at: u64, now: u64) -> String {
    let s = now.saturating_sub(at) / 1000;
    let some = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..=89 => "just now".into(),
        90..=5399 => some((s + 30) / 60, "minute"),
        5400..=129_599 => some((s + 1800) / 3600, "hour"),
        _ => some((s + 43_200) / 86_400, "day"),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A device's line: how it's going with it, and whether that's trouble.
fn peer_line(p: &Peer, now: u64) -> (String, bool) {
    let last = if p.last == 0 {
        "Not synced yet".to_string()
    } else {
        format!("Synced {}", ago(p.last, now))
    };
    if !p.trouble.is_empty() {
        return (format!("{last}  \u{b7}  {}", p.trouble), true);
    }
    if p.near {
        (last, false)
    } else {
        (format!("{last}  \u{b7}  not on this network now"), false)
    }
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{} MB", mb.ceil() as u64)
    }
}

fn state_line(s: &Status) -> String {
    match &s.state {
        State::Off => "Starting\u{2026}".into(),
        State::Looking => "Looking for your devices\u{2026}".into(),
        State::Syncing { with, doing } => match &s.moving {
            Some(m) => format!(
                "{} {with}: song {} of {}, {}",
                if m.sending { "Sending to" } else { "Receiving from" },
                m.done + 1,
                m.of,
                m.name
            ),
            None => format!("With {with}: {doing}"),
        },
        State::Idle if s.peers.is_empty() => "Ready to pair with your first device".into(),
        State::Idle => "By itself about every minute, while quickRS is open on both".into(),
    }
}

impl SettingsView {
    /// A digit, a full stop, Backspace or Esc while a code is entered. Whether it was taken.
    pub(super) fn sync_key(&mut self, ev: &egui::Event) -> bool {
        if self.section != "sync" {
            return false;
        }
        let Some(e) = &mut self.sync_entry else {
            return false;
        };
        match ev {
            egui::Event::Text(s) => {
                s.chars().for_each(|c| {
                    if c != '<' {
                        e.press(c)
                    }
                });
                true
            }
            egui::Event::Paste(s) => {
                s.trim().chars().filter(|c| *c != '<').for_each(|c| e.press(c));
                true
            }
            egui::Event::Key {
                key, pressed: true, ..
            } => match key {
                Key::Backspace => {
                    e.press('<');
                    true
                }
                Key::Escape => {
                    self.acts.push("sync:cancel".into());
                    true
                }
                Key::Enter => {
                    self.acts.push("sync:pair".into());
                    true
                }
                // (the panel's own keys still scroll and switch pages; its shortcuts, the volume's digits among
                // them, wait)
                k => super::nav::nav_key(*k, egui::Modifiers::NONE).is_none(),
            },
            _ => false,
        }
    }

    pub(super) fn draw_sync(&mut self, ui: &mut Ui, st: &mut AppState, body: Rect) -> f32 {
        st.sync.seen();
        let s = st.sync.status();
        let on = st.config.bool(sync::ON, false) || st.sync.staged.is_some();
        let gap = px(24.0);
        let mut y = self.draw_sync_main(ui, st, &s, on, body);
        if on && st.sync.error.is_empty() {
            let b = Rect::from_min_max(pos2(body.min.x, y + gap), body.max);
            y = if let Some((code, until)) = &s.code {
                self.draw_sync_code(ui, &s, code, *until, b)
            } else if self.sync_entry.is_some() {
                self.draw_sync_entry(ui, &s, b)
            } else {
                self.draw_sync_devices(ui, &s, b)
            };
        }
        let b = Rect::from_min_max(pos2(body.min.x, y + gap), body.max);
        self.draw_sync_what(ui, st, &s, on, b)
    }

    /// A card as high as `rows` of content: its inside's left, top and width.
    fn sync_card(ui: &Ui, body: Rect, inside: f32) -> (Rect, f32, f32, f32) {
        let pad = px(22.0);
        let w = snap(body.width().min(760.0));
        let card = Rect::from_min_size(body.min, vec2(w, snap(inside + 2.0 * pad)));
        paint::card(ui.painter(), card, 24.0, false);
        (card, card.min.x + pad, card.min.y + pad, w - 2.0 * pad)
    }

    fn draw_sync_main(&mut self, ui: &mut Ui, st: &AppState, s: &Status, on: bool, body: Rect) -> f32 {
        let th = t();
        let p = ui.painter().clone();
        let row = px(40.0);
        let inside = Self::h_switch("md", true) + if on { px(16.0) + row } else { 0.0 };
        let (card, x, mut y, w) = Self::sync_card(ui, body, inside);
        y += self.switch_row(
            ui,
            x,
            y,
            w,
            "Sync with my other devices",
            "straight over your home Wi-Fi: no account, nothing kept online",
            on,
            &format!("toggle:{}:off", sync::ON),
            "md",
            "",
            700,
        );
        if !on {
            return card.max.y;
        }
        y += px(16.0);
        let r = Rect::from_min_size(pos2(x, y), vec2(w, row));
        let (line, col) = if !st.sync.error.is_empty() {
            (format!("Couldn't start: {}", st.sync.error), th.miss)
        } else if !s.deaf.is_empty() {
            (
                "The other devices can't find this one, but it can still find them".to_string(),
                th.miss,
            )
        } else {
            (state_line(s), th.text_2)
        };
        let mut end = r.max.x;
        if !s.peers.is_empty() {
            let bw = widgets::button_width(ui.ctx(), "Sync now", "", 13.0, false);
            let b = Rect::from_min_size(pos2(r.max.x - bw, r.min.y), vec2(bw, row));
            let style = ButtonStyle {
                size: 13.0,
                r: Some(12.0),
                enabled: s.state == State::Idle,
                ..Default::default()
            };
            self.button(ui, b, "Sync now", "", "sync:now", style);
            end = b.min.x - px(12.0);
        }
        text::draw(
            &p,
            &line,
            pos2(x, centre_y(r)),
            Align2::LEFT_CENTER,
            Style::new(13.0, 600, col),
            Some(end - x),
        );
        card.max.y
    }

    fn draw_sync_devices(&mut self, ui: &mut Ui, s: &Status, body: Rect) -> f32 {
        let th = t();
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let (row, gap, bh) = (px(56.0), px(10.0), px(46.0));
        let how = "On both devices, open this page and turn sync on. Show a code on one, and enter it on the other.";
        let l13 = line_h(&ctx, 13.0);
        let n = s.peers.len() as f32;
        let inside = Self::h_heading(&ctx)
            + n * (row + gap)
            + 2.0 * (l13 + px(2.0))
            + px(14.0)
            + bh
            + if s.paired.is_some() { l13 + px(12.0) } else { 0.0 };
        let (card, x, y, w) = Self::sync_card(ui, body, inside);
        let mut y = self.heading(&p, "YOUR DEVICES", x, y, None, "", "");
        let now = now_ms();
        for peer in &s.peers {
            let r = Rect::from_min_size(pos2(x, y), vec2(w, row));
            paint::display(&p, r, Some(14.0), 4.0);
            let bw = widgets::button_width(&ctx, "Remove", "", 12.0, false);
            let b = Rect::from_min_size(
                pos2(r.max.x - px(10.0) - bw, centre_y(r) - px(17.0)),
                vec2(bw, px(34.0)),
            );
            let style = ButtonStyle {
                size: 12.0,
                r: Some(10.0),
                ..Default::default()
            };
            self.button(ui, b, "Remove", "", &format!("sync:ask:{}", peer.id), style);
            let (line, bad) = peer_line(peer, now);
            let left = r.min.x + px(16.0);
            let room = Some(b.min.x - px(12.0) - left);
            for (words, dy, style) in [
                (peer.name.as_str(), -9.0, Style::new(14.0, 700, th.text)),
                (
                    line.as_str(),
                    11.0,
                    Style::new(12.0, 500, if bad { th.miss } else { th.caption }),
                ),
            ] {
                let at = pos2(left, centre_y(r) + px(dy));
                text::draw(&p, words, at, Align2::LEFT_CENTER, style, room);
            }
            y += row + gap;
        }
        let end = caption_lines(&p, how, x, y, w, 13.0, 2);
        y = end.max(y + 2.0 * (l13 + px(2.0))) + px(14.0);
        let mut bx = x;
        for (label, act) in [
            ("Show a code", "sync:show"),
            ("Enter a code\u{2026}", "sync:enter"),
        ] {
            let bw = widgets::button_width(&ctx, label, "", 14.0, false);
            let r = Rect::from_min_size(pos2(bx, y), vec2(bw, bh));
            let style = ButtonStyle {
                size: 14.0,
                r: Some(14.0),
                primary: s.peers.is_empty() && act == "sync:show",
                ..Default::default()
            };
            self.button(ui, r, label, "", act, style);
            bx = r.max.x + px(12.0);
        }
        y += bh + px(12.0);
        if let Some((ok, words)) = &s.paired {
            let line = if *ok {
                format!("Paired with {words}")
            } else {
                format!("Not paired: {words}")
            };
            let col = if *ok { th.hit } else { th.miss };
            text::draw(
                &p,
                &line,
                pos2(x, y),
                Align2::LEFT_TOP,
                Style::new(13.0, 700, col),
                Some(w),
            );
        }
        card.max.y
    }

    /// The code shown here, large.
    fn draw_sync_code(&mut self, ui: &mut Ui, s: &Status, code: &str, until: Instant, body: Rect) -> f32 {
        let th = t();
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let l13 = line_h(&ctx, 13.0);
        let (box_h, bh) = (px(96.0), px(46.0));
        let inside = Self::h_heading(&ctx) + box_h + px(16.0) + 2.0 * (l13 + px(2.0)) + px(14.0) + bh;
        let (card, x, y, w) = Self::sync_card(ui, body, inside);
        let mins = until
            .saturating_duration_since(Instant::now())
            .as_secs()
            .div_ceil(60);
        let left = format!("for {mins} more minute{}", if mins == 1 { "" } else { "s" });
        let y = self.heading(&p, "ENTER THIS ON THE OTHER DEVICE", x, y, Some(x + w), &left, "");
        let r = Rect::from_min_size(pos2(x, y), vec2(w, box_h));
        paint::display(&p, r, Some(18.0), 4.0);
        let spaced = match code.split_at_checked(3) {
            Some((a, b)) => format!("{a} {b}"),
            None => code.to_string(),
        };
        text::draw(
            &p,
            &spaced,
            pos2(centre_x(r), centre_y(r)),
            Align2::CENTER_CENTER,
            Style::new(52.0, 800, th.text),
            None,
        );
        let mut y = r.max.y + px(16.0);
        let at: Vec<String> = s.addresses.iter().take(2).map(|a| a.to_string()).collect();
        let me = if at.is_empty() {
            format!("This device is {}. It isn't on a home network now.", s.name)
        } else {
            format!("This device is {}, at {}.", s.name, at.join(" or "))
        };
        let how = format!("On the other device: Settings, Sync, Enter a code. {me}");
        let end = caption_lines(&p, &how, x, y, w, 13.0, 2);
        y = end.max(y + 2.0 * (l13 + px(2.0))) + px(14.0);
        let bw = widgets::button_width(&ctx, "Cancel", "", 14.0, false);
        let style = ButtonStyle {
            size: 14.0,
            r: Some(14.0),
            ..Default::default()
        };
        self.button(
            ui,
            Rect::from_min_size(pos2(x, y), vec2(bw, bh)),
            "Cancel",
            "",
            "sync:hide",
            style,
        );
        card.max.y
    }

    /// Entering the other device's code: the devices found at the left, the code and its keys at the right.
    fn draw_sync_entry(&mut self, ui: &mut Ui, s: &Status, body: Rect) -> f32 {
        let th = t();
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let Some(e) = &self.sync_entry else {
            return body.min.y;
        };
        let (on_addr, code, addr, pick) = (e.on_addr, e.code.clone(), e.addr.clone(), e.pick);
        let by_addr = !addr.is_empty() || on_addr;
        let ready = code.len() == DIGITS
            && !s.pairing
            && if by_addr {
                e.address().is_some()
            } else {
                !s.found.is_empty()
            };
        let (kw, kh, kg, box_h, bh) = (px(64.0), px(48.0), px(8.0), px(60.0), px(46.0));
        let pad_w = 3.0 * kw + 2.0 * kg;
        let inside = Self::h_heading(&ctx) + box_h + px(14.0) + 4.0 * kh + 3.0 * kg + px(18.0) + bh;
        let (card, x, y, w) = Self::sync_card(ui, body, inside);
        let top = self.heading(&p, "ENTER THE OTHER DEVICE'S CODE", x, y, None, "", "");
        // the devices found
        let left_w = w - pad_w - px(28.0);
        let mut y = top;
        let names: Vec<String> = s.found.iter().filter_map(|f| f.pairing.clone()).take(4).collect();
        for (i, name) in names.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, y), vec2(left_w, px(44.0)));
            let style = ButtonStyle {
                size: 14.0,
                r: Some(12.0),
                active: !by_addr && i == pick.min(names.len() - 1),
                align: widgets::Align::Left,
                ..Default::default()
            };
            self.button(ui, r, name, "", &format!("sync:pick:{i}"), style);
            y = r.max.y + px(8.0);
        }
        if names.is_empty() {
            let looking = "Looking for a device that shows a code\u{2026} Both need to be on the same Wi-Fi.";
            y = caption_lines(&p, looking, x, y + px(4.0), left_w, 13.0, 3) + px(10.0);
        }
        // the address of one that isn't found
        if by_addr {
            let r = Rect::from_min_size(pos2(x, y), vec2(left_w, px(44.0)));
            paint::display(&p, r, Some(12.0), 4.0);
            if on_addr {
                paint::ring(&p, r, Some(12.0), 2.0, th.accent, false);
            }
            let (words, col) = if addr.is_empty() {
                ("such as 192.168.1.20", th.caption)
            } else {
                (addr.as_str(), th.text)
            };
            text::draw(
                &p,
                words,
                pos2(r.min.x + px(14.0), centre_y(r)),
                Align2::LEFT_CENTER,
                Style::new(16.0, 700, col),
                Some(left_w - px(28.0)),
            );
            self.hit(ui, r, "sync:onaddr");
        } else {
            let label = "Not listed? Enter its address";
            let bw = widgets::button_width(&ctx, label, "", 12.0, false).min(left_w);
            let r = Rect::from_min_size(pos2(x, y), vec2(bw, px(34.0)));
            let style = ButtonStyle {
                size: 12.0,
                r: Some(10.0),
                plain: true,
                ..Default::default()
            };
            self.button(ui, r, label, "", "sync:onaddr", style);
        }
        // the code
        let kx = x + w - pad_w;
        let r = Rect::from_min_size(pos2(kx, top), vec2(pad_w, box_h));
        paint::display(&p, r, Some(14.0), 4.0);
        if !on_addr {
            paint::ring(&p, r, Some(14.0), 2.0, th.accent, false);
        }
        let step = (pad_w - px(28.0)) / DIGITS as f32;
        for i in 0..DIGITS {
            let at = pos2(r.min.x + px(14.0) + (i as f32 + 0.5) * step, centre_y(r));
            match code.get(i..=i) {
                Some(d) => text::draw(
                    &p,
                    d,
                    at,
                    Align2::CENTER_CENTER,
                    Style::new(28.0, 800, th.text),
                    None,
                ),
                None => text::draw(
                    &p,
                    "\u{2013}",
                    at,
                    Align2::CENTER_CENTER,
                    Style::new(20.0, 600, th.caption),
                    None,
                ),
            };
        }
        self.hit(ui, r, "sync:oncode");
        let ky = r.max.y + px(14.0);
        for (i, k) in ["1", "2", "3", "4", "5", "6", "7", "8", "9", ".", "0", "<"]
            .into_iter()
            .enumerate()
        {
            if k == "." && !on_addr {
                continue;
            }
            let (cx, cy) = ((i % 3) as f32, (i / 3) as f32);
            let r = Rect::from_min_size(pos2(kx + cx * (kw + kg), ky + cy * (kh + kg)), vec2(kw, kh));
            let label = if k == "<" { "Del" } else { k };
            let style = ButtonStyle {
                size: if k == "<" { 13.0 } else { 18.0 },
                r: Some(12.0),
                ..Default::default()
            };
            self.button(ui, r, label, "", &format!("sync:key:{k}"), style);
        }
        // Pair and Cancel
        let y = ky + 4.0 * kh + 3.0 * kg + px(18.0);
        let label = if s.pairing { "Pairing\u{2026}" } else { "Pair" };
        let bw = widgets::button_width(&ctx, "Pairing\u{2026}", "", 14.0, false).max(px(110.0));
        let pair = Rect::from_min_size(pos2(x, y), vec2(bw, bh));
        let style = ButtonStyle {
            size: 14.0,
            r: Some(14.0),
            ..Default::default()
        };
        self.button(
            ui,
            pair,
            label,
            "",
            "sync:pair",
            ButtonStyle {
                primary: ready,
                enabled: ready,
                ..style
            },
        );
        let cw = widgets::button_width(&ctx, "Cancel", "", 14.0, false);
        let cancel = Rect::from_min_size(pos2(pair.max.x + px(12.0), y), vec2(cw, bh));
        self.button(ui, cancel, "Cancel", "", "sync:cancel", style);
        if let Some((false, why)) = &s.paired {
            let why = &format!("Not paired: {why}");
            let sx = cancel.max.x + px(16.0);
            text::draw(
                &p,
                why,
                pos2(sx, centre_y(cancel)),
                Align2::LEFT_CENTER,
                Style::new(13.0, 700, th.miss),
                Some(x + w - sx),
            );
        }
        card.max.y
    }

    fn draw_sync_what(&mut self, ui: &mut Ui, st: &AppState, s: &Status, on: bool, body: Rect) -> f32 {
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();
        let l13 = line_h(&ctx, 13.0);
        let songs = if on && s.songs.0 > 0 {
            format!(
                "{} here, {}: your folders, not the game's own",
                s.songs.0,
                size(s.songs.1)
            )
        } else {
            "the songs in your folders, not the game's own".to_string()
        };
        let rows = [
            (sync::SONGS, "Songs", songs),
            (
                sync::SCORES,
                "Scores and practice",
                "scores, favourites, play counts, speeds, levels and the runs you can review".into(),
            ),
            (
                sync::SETTINGS,
                "Settings",
                "the look, the highway and the tiles; never devices, volumes, delays or folders".into(),
            ),
        ];
        let notes = "Each device chooses for itself, and something is synced when both have it on. A song deleted on one \
                     device stays on the others. RS's keys aren't synced: psarc songs need them on each device.";
        let sw = Self::h_switch("md", true);
        let gone = on && s.gone > 0;
        let bh = px(38.0);
        let inside = Self::h_heading(&ctx)
            + 3.0 * (sw + px(14.0))
            + if gone { bh + px(14.0) } else { 0.0 }
            + 3.0 * (l13 + px(2.0));
        let (card, x, y, w) = Self::sync_card(ui, body, inside);
        let mut y = self.heading(&p, "WHAT TO SYNC", x, y, None, "", "");
        for (key, label, hint) in rows {
            let is = st.config.bool(key, true);
            y += self.switch_row(
                ui,
                x,
                y,
                w,
                label,
                &hint,
                is,
                &format!("toggle:{key}"),
                "md",
                "",
                700,
            ) + px(14.0);
        }
        if gone {
            let label = if s.gone == 1 {
                "Get back the song deleted here".to_string()
            } else {
                format!("Get back the {} songs deleted here", s.gone)
            };
            let bw = widgets::button_width(&ctx, &label, "", 13.0, false);
            let style = ButtonStyle {
                size: 13.0,
                r: Some(12.0),
                ..Default::default()
            };
            let r = Rect::from_min_size(pos2(x, y), vec2(bw, bh));
            self.button(ui, r, &label, "", "sync:back", style);
            y += bh + px(14.0);
        }
        caption_lines(&p, notes, x, y, w, 13.0, 3);
        card.max.y
    }

    /// The page's buttons.
    pub(super) fn sync_act(&mut self, st: &mut AppState, arg: &str) {
        let (verb, arg) = arg.split_once(':').unwrap_or((arg, ""));
        let s = st.sync.status();
        let Some(service) = st.sync.service() else {
            return;
        };
        match verb {
            "now" => service.sync_now(),
            "show" => service.show_code(),
            "hide" => service.hide_code(),
            "enter" => {
                self.sync_entry = Some(Entry::default());
                service.look(true);
            }
            "cancel" => {
                self.sync_entry = None;
                service.look(false);
            }
            "ask" => {
                let name = s
                    .peers
                    .iter()
                    .find(|p| p.id == arg)
                    .map_or("this device", |p| p.name.as_str());
                self.confirm = Some(Confirm {
                    title: format!("Stop syncing with {name}?"),
                    text:
                        "What's already on each device stays there. To sync again, pair them with a new code."
                            .into(),
                    action: format!("sync:remove:{arg}"),
                    ok: "Remove",
                });
            }
            "remove" => service.unpair(arg),
            "back" => {
                service.forget_gone();
                self.say("They come back at the next sync");
            }
            _ => {
                let Some(e) = &mut self.sync_entry else {
                    return;
                };
                match verb {
                    "key" => {
                        if let Some(k) = arg.chars().next() {
                            e.press(k);
                        }
                    }
                    "onaddr" => e.on_addr = true,
                    "oncode" => e.on_addr = false,
                    "pick" => {
                        e.pick = arg.parse().unwrap_or(0);
                        e.addr.clear();
                        e.on_addr = false;
                    }
                    "pair" if e.code.len() == DIGITS && !s.pairing => {
                        e.sent = true;
                        if !e.addr.is_empty() {
                            match e.address() {
                                Some(a) => service.pair_at(a, &e.code),
                                None => {
                                    e.sent = false;
                                    self.say("An address has four numbers, such as 192.168.1.20")
                                }
                            }
                        } else if let Some(f) = s.found.get(e.pick.min(s.found.len().saturating_sub(1))) {
                            service.pair(f.addr, &e.code);
                        } else {
                            e.sent = false;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Paired, or a wrong code: the entry closed, or cleared for another try.
    pub(super) fn sync_paired(&mut self, st: &AppState) {
        let Some(e) = self.sync_entry.as_mut().filter(|e| e.sent) else {
            return;
        };
        let s = st.sync.status();
        match s.paired {
            Some((true, _)) => self.sync_entry = None,
            Some((false, _)) if !s.pairing => {
                e.sent = false;
                e.code.clear();
                // (looking stops while it pairs: again, for the next try)
                if let Some(v) = st.sync.service() {
                    v.look_again();
                }
            }
            _ => {}
        }
    }

    /// The screenshots: a code half entered.
    pub(super) fn stage_sync_entry(&mut self) {
        self.sync_entry = Some(Entry {
            code: "4071".into(),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_fill_the_code_or_the_address() {
        let mut e = Entry::default();
        "12.3a4567".chars().for_each(|c| e.press(c));
        assert_eq!(e.code, "123456", "digits only, and no more than there are");
        e.press('<');
        assert_eq!(e.code, "12345");
        e.on_addr = true;
        "192.168.1.20".chars().for_each(|c| e.press(c));
        assert_eq!(e.address(), Some(Ipv4Addr::new(192, 168, 1, 20)));
        assert_eq!(e.code, "12345");
        e.addr = "192.168.1".into();
        assert_eq!(e.address(), None);
    }

    #[test]
    fn times_in_words() {
        let t = |s: u64| ago(1_000_000, 1_000_000 + s * 1000);
        assert_eq!(t(20), "just now");
        assert_eq!(t(95), "2 minutes ago");
        assert_eq!(t(3600), "60 minutes ago");
        assert_eq!(t(7200), "2 hours ago");
        assert_eq!(t(3 * 86_400), "3 days ago");
        assert_eq!(ago(5000, 0), "just now", "a clock that's behind");
        let p = Peer {
            name: "Tablet".into(),
            near: true,
            ..Default::default()
        };
        assert_eq!(peer_line(&p, 0), ("Not synced yet".into(), false));
    }
}
