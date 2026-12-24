//! The signs between and around the notes: slides, hammer-ons, pull-offs, bends, tuplets and repeats.
//!
//! Each sign is found by laying its shape over the picture: it counts only if ink follows the whole shape. What doesn't
//! fit is left alone, and its bar is reported as holding something unread.

use std::collections::BTreeSet;

use crate::bars::{Bar, Beat, Bend, Frac, Hopo, Note, Slide, frac, whole};
use crate::glyphs::Glyphs;
use crate::img::{Gray, Mask, Zone, runs, runs_of};

/// The space between strings every staff is scaled to, in pixels.
pub const SP: f64 = 14.4;

/// n notes in the time of how many.
fn in_time_of(n: i64) -> Option<i64> {
    match n {
        3 => Some(2),
        5..=7 => Some(4),
        _ => None,
    }
}

type Path = Vec<(f64, f64)>;

fn px(v: f64) -> i32 {
    v.round_ties_even() as i32
}

/// `n` points along `f`, which goes from 0 to 1.
fn path(n: usize, f: impl Fn(f64) -> (f64, f64)) -> Path {
    (0..n).map(|i| f(i as f64 / (n - 1) as f64)).collect()
}

/// One staff's picture, asked 'is there ink along this path?'
pub struct Page<'a> {
    pub ink: &'a Gray,
    /// The rows of the string lines.
    pub yi: &'a [i32],
    /// The ink nothing has accounted for yet.
    pub free: Gray,
    /// What the signs found here account for.
    pub erase: Mask,
    /// Where string lines and notes cover what's under them.
    pub hidden: Mask,
}

impl<'a> Page<'a> {
    pub fn new(ink: &'a Gray, clean: &Gray, yi: &'a [i32], used: &Mask) -> Page<'a> {
        let mut free = clean.clone();
        for (f, u) in free.px.iter_mut().zip(&used.on) {
            if *u {
                *f = 0;
            }
        }
        let mut hidden = used.clone();
        for y in yi {
            hidden.fill(y - 2, y + 3, 0, ink.w as i32, true);
        }
        Page {
            ink,
            yi,
            free,
            erase: Mask::new(ink.w, ink.h),
            hidden,
        }
    }

    fn size(&self) -> (usize, usize) {
        (self.ink.h, self.ink.w)
    }

    fn zone(&self, y: (i32, i32), x: (i32, i32), level: u8) -> Zone<impl Fn(usize, usize) -> bool + '_> {
        Zone::new(self.size(), y, x, move |y, x| self.free.at(y, x) > level)
    }

    /// The share of a path that's inked, leaving out what the string lines and notes cover, and how much was looked
    /// at. Ink one pixel above or below counts.
    fn along(&self, p: &[(f64, f64)], level: u8) -> (f64, f64) {
        let (h, w) = (self.ink.h as i32, self.ink.w as i32);
        let (mut on, mut seen) = (0, 0);
        for (x, y) in p {
            let (x, y) = (px(*x), px(*y));
            if x < 0 || x >= w || y < 1 || y >= h - 1 {
                return (0.0, 0.0);
            }
            let (x, y) = (x as usize, y as usize);
            if self.hidden.at(y, x) {
                continue;
            }
            seen += 1;
            on += (y - 1..y + 2).any(|y| self.free.at(y, x) > level) as usize;
        }
        (on as f64 / seen.max(1) as f64, seen as f64 / p.len() as f64)
    }

    /// A drawn line is thin: just above and below it the paper is mostly blank.
    fn thin(&self, p: &Path, off: i32) -> bool {
        [-off, off].iter().all(|d| {
            let n = p
                .iter()
                .filter(|(x, y)| {
                    let y = (px(*y) + d).clamp(0, self.ink.h as i32 - 1) as usize;
                    self.free.at(y, px(*x) as usize) > 90
                })
                .count();
            (n as f64 / p.len() as f64) < 0.45
        })
    }

    fn rub(&mut self, p: &Path) {
        for (x, y) in p {
            let (x, y) = (px(*x), px(*y));
            self.erase.fill(y - 3, y + 4, x - 1, x + 2, true);
        }
    }
}

/// Half the width a note takes on its line.
fn wide(c: &Beat, n: usize) -> i32 {
    match c.notes[n].fret {
        _ if c.ghost => 18,
        Some(f) if f > 9 => 11,
        _ => 7,
    }
}

/// The beats with notes, by index.
fn played(cols: &[Beat]) -> Vec<usize> {
    (0..cols.len()).filter(|i| !cols[*i].notes.is_empty()).collect()
}

/// A straight stroke from column p to q across string y, climbing or falling.
fn find_line(pg: &Page, p: i32, q: i32, y: i32, climbs: bool) -> Option<Path> {
    let way = if climbs { 1.0 } else { -1.0 };
    let (pf, qf, y) = (p as f64, q as f64, y as f64);
    let mut found: Vec<(f64, Path)> = Vec::new();
    for a in [3.0, 4.0, 5.0, 6.0] {
        for b in [3.0, 4.0, 5.0, 6.0] {
            for i in [0.0, 2.0, 4.0, 6.0] {
                for j in [0.0, 2.0, 4.0, 6.0] {
                    let long = qf - j - pf - i;
                    if long < 7.0 {
                        continue;
                    }
                    let l = path(40, |u| (pf + i + long * u, y + way * (a - (a + b) * u)));
                    let (v, seen) = pg.along(&l, 70);
                    if v >= 0.9 && seen > 0.3 {
                        found.push((v + long * 0.001, l));
                    }
                }
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().take(6).map(|f| f.1).find(|l| pg.thin(l, 5))
}

/// A slur from column p to q over (or under) string y: its path, and whether it's under.
fn find_arc(pg: &Page, p: i32, q: i32, y: i32) -> Option<(Path, bool)> {
    let (pf, qf, y) = (p as f64, q as f64, y as f64);
    let mut best: Option<(f64, Path, bool)> = None;
    for under in [false, true] {
        let side = if under { 1.0 } else { -1.0 };
        for base in [2.0, 4.0, 6.0, 8.0] {
            for h in [2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 10.0, 12.0, 14.0] {
                for i in [0.0, 3.0] {
                    for j in [0.0, 3.0] {
                        let long = qf - j - pf - i;
                        if long < 7.0 {
                            continue;
                        }
                        let l = path(50, |u| {
                            (pf + i + long * u, y + side * (base + h * 4.0 * u * (1.0 - u)))
                        });
                        let (v, seen) = pg.along(&l, 45);
                        let s = v + h * 0.001;
                        if v < 0.88 || seen < 0.4 || best.as_ref().is_some_and(|b| b.0 >= s) {
                            continue;
                        }
                        let mid = &l[12..38];
                        if pg.along(mid, 45).0 < 0.9 {
                            continue;
                        }
                        // curved, not straight: nothing on the chord between its ends
                        let chord: Path = mid.iter().map(|m| (m.0, l[0].1)).collect();
                        if h >= 5.0 && pg.along(&chord, 90).0 > 0.5 {
                            continue;
                        }
                        best = Some((s, l, under));
                    }
                }
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

pub fn slides_and_slurs(pg: &mut Page, cols: &mut [Beat]) {
    let line = played(cols);
    for i in 0..line.len() {
        let c = line[i];
        for n in 0..cols[c].notes.len() {
            let note = &cols[c].notes[n];
            let Some(fret) = note.fret else { continue };
            let (string, y) = (note.line, pg.yi[note.line]);
            let p = cols[c].x as i32 + wide(&cols[c], n);
            let mut under: Vec<(usize, usize, i32)> = vec![(c, n, fret)];
            for &d in line.iter().skip(i + 1).take(6) {
                let Some(m) = cols[d].notes.iter().position(|m| m.line == string) else {
                    break;
                };
                let Some(to) = cols[d].notes[m].fret else { break };
                let from = under[under.len() - 1].2;
                under.push((d, m, to));
                let q = cols[d].x as i32 - wide(&cols[d], m);
                if under.len() == 2
                    && to != fret
                    && q - p >= 7
                    && let Some(l) = find_line(pg, p, q, y, from < to)
                {
                    cols[c].notes[n].signs.slide = Some(Slide::Shift);
                    pg.rub(&l);
                }
                if cols[c].notes[n].signs.slur || under.windows(2).any(|w| w[0].2 == w[1].2) {
                    break;
                }
                let Some((arc, below)) = find_arc(pg, p, q, y) else {
                    continue;
                };
                pg.rub(&arc);
                let m = (arc.iter().map(|a| a.0).sum::<f64>() / arc.len() as f64) as i32;
                let ys = arc.iter().map(|a| a.1);
                // an H, P or sl. written on the slur
                if below {
                    let e = ys.fold(f64::MIN, f64::max) as i32;
                    pg.erase.fill(e, e + 14, m - 7, m + 8, true);
                } else {
                    let e = ys.fold(f64::MAX, f64::min) as i32;
                    pg.erase.fill(e - 13, e + 1, m - 7, m + 8, true);
                }
                for w in under.windows(2) {
                    let ((c0, n0, f0), (c1, n1, f1)) = (w[0], w[1]);
                    let a = &mut cols[c0].notes[n0].signs;
                    a.slur = true;
                    if a.slide.is_some() {
                        a.slide = Some(Slide::Legato);
                    } else {
                        let k = if f1 > f0 { Hopo::Hammer } else { Hopo::Pull };
                        a.hopo = Some(k);
                        cols[c1].notes[n1].signs.from = Some(k);
                    }
                }
                break;
            }
        }
    }
}

/// A short stroke beside beat `c`, right (1) or left (-1) of it, that stands alone: whether it climbs, and its path.
fn stub(pg: &Page, cols: &[Beat], c: usize, w: i32, y: i32, sign: i32) -> Option<(bool, Path)> {
    let x = cols[c].x as i32;
    for long in [16, 14, 12, 10, 8] {
        let (a, b) = (x + sign * w, x + sign * (w + long));
        let (p, q) = (a.min(b), a.max(b));
        let taken = |(i, d): (usize, &Beat)| {
            i != c && (p - 6) as f64 != d.x && ((p - 6) as f64..(q + 6) as f64).contains(&d.x)
        };
        if p < 6 || cols.iter().enumerate().any(taken) {
            continue;
        }
        for climbs in [true, false] {
            let Some(l) = find_line(pg, p, q, y, climbs) else {
                continue;
            };
            // it stands alone: a digit, a bracket or a curve has more ink around it
            let own: BTreeSet<(i32, i32)> = l
                .iter()
                .flat_map(|(x, y)| {
                    let (x, y) = (px(*x), px(*y));
                    (-2..3).flat_map(move |d| (-1..2).map(move |e| (y + d, x + e)))
                })
                .collect();
            let around = Zone::new(pg.size(), (y - 11, y + 12), (p - 4, q + 5), |y, x| {
                pg.free.at(y, x) > 70 && !pg.hidden.at(y, x) && !own.contains(&(y as i32, x as i32))
            });
            if around.sum() <= 3 {
                return Some((climbs, l));
            }
        }
    }
    None
}

/// Short strokes with no note at the other end: slides into and out of a note. Runs last, on ink nothing else has
/// claimed.
pub fn stubs(pg: &mut Page, cols: &mut [Beat]) {
    for c in played(cols) {
        if cols[c].tie {
            continue;
        }
        for n in 0..cols[c].notes.len() {
            let note = &cols[c].notes[n];
            if note.fret.is_none() {
                continue;
            }
            let (y, w, x) = (pg.yi[note.line], wide(&cols[c], n), cols[c].x as i32);
            if note.signs.slide.is_none()
                && !note.signs.slur
                && let Some((up, l)) = stub(pg, cols, c, w, y, 1)
            {
                pg.rub(&l);
                cols[c].notes[n].signs.out = Some(up);
            }
            let left = Zone::new(pg.size(), (y - 6, y + 7), (x - w - 6, x - w), |y, x| {
                pg.erase.at(y, x)
            });
            if !left.any()
                && let Some((up, l)) = stub(pg, cols, c, w, y, -1)
            {
                pg.rub(&l);
                cols[c].notes[n].signs.into = Some(up);
            }
        }
    }
}

/// Filled arrowheads: (x, row of the tip, row of the base).
fn heads(pg: &Page, up: bool) -> Vec<(f64, i32, i32)> {
    let ink = |y: i32, x: usize| pg.free.at(y as usize, x) > 110;
    let (h, w) = (pg.free.h as i32, pg.free.w);
    let count = |y: i32, s: usize, e: usize| (s..e).filter(|x| ink(y, *x)).count();
    let k = if up { -1 } else { 1 };
    let mut out = Vec::new();
    // rows widening from a tip of 1-3 px to a base of 5-10 px within 4-11 rows
    for y in (pg.yi[0] - 50).max(0) + 12..pg.yi[pg.yi.len() - 1] {
        for (s, e) in runs((0..w).map(|x| ink(y, x))) {
            if !(5..=11).contains(&(e - s)) || s == 0 {
                continue;
            }
            let m = (s + e - 1) as f64 / 2.0;
            let mut ws = vec![e - s];
            let mut yy = y + k;
            while (0..h).contains(&yy) && ws.len() < 14 {
                let r = runs((s - 1..(e + 1).min(w)).map(|x| ink(yy, x)));
                let [(a, b)] = r[..] else { break };
                let mid = s as f64 - 1.0 + (a + b - 1) as f64 / 2.0;
                if b - a > ws[ws.len() - 1] || (mid - m).abs() > 1.6 {
                    break;
                }
                ws.push(b - a);
                yy += k;
            }
            let back = if (0..h).contains(&(y - k)) {
                count(y - k, s, e)
            } else {
                0
            };
            let blank = !(0..h).contains(&yy) || count(yy, s, e) == 0;
            let tip = ws[ws.len() - 1];
            if (4..=12).contains(&ws.len())
                && tip <= 3
                && ws[0] - tip >= 3
                && back <= 4
                && blank
                && ws.iter().collect::<BTreeSet<_>>().len() >= 3
            {
                out.push((m, yy - k, y));
            }
        }
    }
    out.sort_by_key(|h| -(h.2 - h.1).abs());
    let mut keep: Vec<(f64, i32, i32)> = Vec::new();
    for h in out {
        if keep
            .iter()
            .all(|k| (h.0 - k.0).abs() > 5.0 || (h.1 - k.1).abs() > 6)
        {
            keep.push(h);
        }
    }
    keep.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    keep
}

/// Whether a line runs down from an arrowhead, so that it isn't part of a letter or a number.
fn shaft(pg: &Page, x: f64, base: i32) -> bool {
    let x = px(x);
    let line = pg.zone((base + 1, base + 13), (x - 2, x + 3), 90).rows();
    let on = line.iter().filter(|c| **c > 0).count();
    on as f64 > 0.8 * line.len() as f64
        && pg
            .zone((base + 3, base + 13), (x - 6, x + 7), 90)
            .rows()
            .iter()
            .all(|c| *c <= 5)
}

/// The curve from a to b that leaves sideways and arrives upright; `bend` 0 is a straight line.
fn bow(a: (f64, f64), b: (f64, f64), bend: f64) -> Path {
    let cx = (a.0 + b.0) / 2.0 + bend * (b.0 - a.0) / 2.0;
    let cy = (a.1 + b.1) / 2.0 + bend * (a.1 - b.1) / 2.0;
    path(60, |u| {
        let v = 1.0 - u;
        (
            v * v * a.0 + 2.0 * u * v * cx + u * u * b.0,
            v * v * a.1 + 2.0 * u * v * cy + u * u * b.1,
        )
    })
}

fn follow(pg: &Page, a: (f64, f64), b: (f64, f64)) -> Option<(f64, Path)> {
    let mut best: Option<(f64, Path)> = None;
    for dx in [-2.0, 0.0, 2.0, 4.0] {
        for dy in [-4.0, -2.0, 0.0, 2.0] {
            for bend in [0.0, 0.3, 0.5, 0.7, 0.85, 1.0] {
                let l = bow((a.0 + dx, a.1 + dy), b, bend);
                let (v, seen) = pg.along(&l, 70);
                if v >= 0.88 && seen > 0.3 && best.as_ref().is_none_or(|b| v > b.0) {
                    best = Some((v, l));
                }
            }
        }
    }
    best
}

struct Peak {
    beat: usize,
    note: usize,
    x: i32,
    y: i32,
    down: Path,
    up: Path,
}

/// A bend and its release drawn as one line, where the tip of the bend's own arrow is hidden: from a note up to a
/// peak and down to the arrowhead at x.
fn up_and_over(pg: &Page, cols: &[Beat], x: f64, base: i32, done: &[(usize, usize)]) -> Option<Peak> {
    let mut best: Option<(f64, Peak)> = None;
    for c in played(cols) {
        let cx = cols[c].x;
        if !(16.0 < x - cx && x - cx < 100.0) {
            continue;
        }
        for n in 0..cols[c].notes.len() {
            let note = &cols[c].notes[n];
            if note.fret.is_none() || done.contains(&(c, n)) {
                continue;
            }
            let y = pg.yi[note.line];
            for by in ((pg.yi[0] - 50).max(2)..base.min(y) - 7).step_by(3) {
                for bx in (cx as i32 + 8..x as i32 - 6).step_by(2) {
                    if !pg.zone((by, by + 8), (bx - 1, bx + 2), 89).any() {
                        continue;
                    }
                    let (fx, fy) = (bx as f64, by as f64);
                    let from = (cx + wide(&cols[c], n) as f64, y as f64);
                    let Some(up) = follow(pg, from, (fx, fy + 6.0)) else {
                        continue;
                    };
                    let Some(down) = follow(pg, (fx + 2.0, fy + 2.0), (x, base as f64 - 1.0)) else {
                        continue;
                    };
                    let s = up.0 + down.0;
                    if best.as_ref().is_none_or(|b| s > b.0) {
                        best = Some((
                            s,
                            Peak {
                                beat: c,
                                note: n,
                                x: bx,
                                y: by,
                                down: down.1,
                                up: up.1,
                            },
                        ));
                    }
                }
            }
        }
    }
    best.map(|b| b.1)
}

const NO_SIZE: &str = "bend whose size could not be read, taken as a full bend";

fn set_bend(g: &Glyphs, pg: &Page, beat: &mut Beat, note: usize, at: (f64, i32), pre: bool) {
    let half = g.bend_size(pg.ink, at.0, at.1);
    beat.notes[note].signs.bend = Some(Bend {
        to: half.unwrap_or(2.0),
        pre,
        release: false,
    });
    if half.is_none() {
        beat.warn.push(NO_SIZE.into());
    }
}

/// The line up from a note bent before it's picked can read as a fret 1 on each string it crosses, and as a staccato
/// dot over the staff: a printed 1 has paper above and below it, the line hasn't.
fn drop_shafts(pg: &Page, cols: &mut [Beat], x: f64) {
    let solid = |y0: i32, y1: i32| {
        let near = (x as i32 - 1, x as i32 + 3);
        let ink = |y, x| pg.ink.at(y, x) > 70;
        Zone::new((pg.ink.h, pg.ink.w), (y0, y1), near, ink)
            .rows()
            .iter()
            .all(|c| *c > 0)
    };
    for c in cols.iter_mut().filter(|c| (c.x - x).abs() <= 3.0) {
        let lowest = c.notes.iter().map(|n| n.line).max();
        let shaft = |n: &Note| {
            let y = pg.yi[n.line];
            n.fret == Some(1) && Some(n.line) != lowest && solid(y - 9, y + 6)
        };
        let gone: Vec<usize> = c.notes.iter().filter(|n| shaft(n)).map(|n| n.line).collect();
        c.notes.retain(|n| !gone.contains(&n.line));
        c.warn.retain(|w| {
            !gone
                .iter()
                .any(|l| *w == format!("unsure fret 1 on string {}", l + 1))
        });
        c.stacc &= !solid(pg.yi[0] - 12, pg.yi[0] - 2);
    }
}

/// Bends and releases; returns where there are arrows that couldn't be followed to a note.
pub fn bends(g: &Glyphs, pg: &mut Page, cols: &mut [Beat]) -> Vec<f64> {
    let up = heads(pg, true);
    for h in &up {
        drop_shafts(pg, cols, h.0);
    }
    let line = played(cols);
    let mut lost = Vec::new();
    let mut tops: Vec<(f64, i32, usize, usize)> = Vec::new();
    for (x, tip, base) in up {
        // (how well it follows, how near), beat, note, the path (none: straight up from the note)
        let mut best: Option<((f64, f64), usize, usize, Option<Path>)> = None;
        for &c in &line {
            let off = x - cols[c].x;
            if !(-4.0..=60.0).contains(&off) {
                continue;
            }
            for n in 0..cols[c].notes.len() {
                let note = &cols[c].notes[n];
                let y = pg.yi[note.line];
                if note.fret.is_none() || base > y - 5 {
                    continue;
                }
                let f = if off.abs() <= 3.0 {
                    let (a, b) = (y as f64 - 9.0, base as f64 + 2.0);
                    let (v, seen) = pg.along(&path(40, |u| (x, a + (b - a) * u)), 70);
                    (seen > 0.2 && v >= 0.9).then_some((v, None))
                } else {
                    let from = (cols[c].x + wide(&cols[c], n) as f64, y as f64);
                    follow(pg, from, (x, base as f64 + 1.0)).map(|f| (f.0, Some(f.1)))
                };
                if let Some((v, l)) = f {
                    let k = (v, -off.abs());
                    if best.as_ref().is_none_or(|b| k > b.0) {
                        best = Some((k, c, n, l));
                    }
                }
            }
        }
        let xi = x as i32;
        let Some((_, c, n, l)) = best else {
            if tip < pg.yi[0] - 4 && shaft(pg, x, base) {
                lost.push(x);
            }
            continue;
        };
        set_bend(g, pg, &mut cols[c], n, (x, tip), l.is_none());
        match l {
            Some(l) => pg.rub(&l),
            None => {
                let y = pg.yi[cols[c].notes[n].line];
                pg.erase.fill(tip, y, xi - 4, xi + 5, true);
            }
        }
        pg.erase.fill(tip - 1, base + 2, xi - 6, xi + 7, true);
        tops.push((x, tip, c, n));
    }
    for (x, tip, base) in heads(pg, false) {
        let mut by_x = tops.clone();
        by_x.sort_by(|a, b| b.0.total_cmp(&a.0));
        // leaves the top sideways, comes down upright
        let found = by_x
            .iter()
            .filter(|t| 3.0 < x - t.0 && x - t.0 < 90.0)
            .find_map(|t| {
                [0, 3, 6, 9].iter().find_map(|d| {
                    let from = (t.0 + 2.0, (t.1 + d) as f64);
                    follow(pg, from, (x, base as f64 - 1.0)).map(|f| (t.2, t.3, f.1))
                })
            });
        let (c, n, down) = match found {
            Some(f) => f,
            None => {
                let done: Vec<_> = tops.iter().map(|t| (t.2, t.3)).collect();
                let Some(k) = up_and_over(pg, cols, x, base, &done) else {
                    continue;
                };
                set_bend(g, pg, &mut cols[k.beat], k.note, (k.x as f64, k.y), false);
                pg.rub(&k.up);
                pg.erase.fill(k.y - 1, k.y + 11, k.x - 6, k.x + 7, true);
                (k.beat, k.note, k.down)
            }
        };
        if let Some(b) = &mut cols[c].notes[n].signs.bend {
            b.release = true;
        }
        pg.rub(&down);
        let xi = x as i32;
        pg.erase.fill(base - 1, tip + 2, xi - 6, xi + 7, true);
    }
    lost
}

/// Small lone 3s, 5s, 6s and 7s above the staff or under the beams.
pub fn group_numbers(g: &Glyphs, pg: &Page) -> Vec<(f64, i64)> {
    let (top, bot) = (pg.yi[0], pg.yi[pg.yi.len() - 1]);
    let mut out = Vec::new();
    for rows in [((top - 46).max(0), top - 3), (bot + 36, bot + 66)] {
        let z = |x: (i32, i32)| Zone::new(pg.size(), rows, x, |y, x| pg.ink.at(y, x) > 110);
        let cols = z((0, pg.ink.w as i32)).cols();
        let mut spots = Vec::new();
        for (s, e) in runs_of(&cols) {
            if e - s > 13 {
                // inside a bracket: look at what stands taller than its line
                spots.extend(
                    runs(cols[s..e].iter().map(|c| *c >= 4))
                        .into_iter()
                        .map(|(p, q)| (s + p, s + q)),
                );
            } else {
                spots.push((s, e));
            }
        }
        for (p, q) in spots {
            let (pi, qi) = (p as i32, q as i32);
            if !(3..=12).contains(&(q - p)) {
                continue;
            }
            let tall = runs_of(&z((pi, qi)).rows())
                .into_iter()
                .filter(|r| r.1 - r.0 >= 6)
                .collect::<Vec<_>>();
            let [(u, v)] = tall[..] else { continue };
            let (u, v) = (rows.0 + u as i32, rows.0 + v as i32);
            let beside = |x| Zone::new(pg.size(), (u, v), x, |y, x| pg.ink.at(y, x) > 110).sum();
            if v - u > 15 || beside((pi - 7, pi)) + beside((qi, qi + 7)) > 8 {
                continue;
            }
            if let Some(n) = g
                .likely_number(pg.ink, (u, v, pi, qi))
                .filter(|n| in_time_of(*n).is_some())
            {
                out.push(((p + q - 1) as f64 / 2.0, n));
            }
        }
    }
    out
}

/// If the bar is too long, squeeze the groups that have a number, each found by where its number stands.
pub fn apply_groups(bar: &mut Bar, want: Frac) {
    let total: Frac = bar.beats.iter().map(|c| c.dur).sum();
    if total <= want || bar.groups.is_empty() {
        return;
    }
    let beats = &bar.beats;
    let mut picks: Vec<(f64, usize, usize, i64)> = Vec::new();
    for &(x, n) in &bar.groups {
        let mut best: Option<(f64, usize, usize, i64)> = None;
        for i in 0..beats.len() {
            for j in i + 2..=beats.len().min(i + n as usize) {
                let g = &beats[i..j];
                let unit = g.iter().map(|c| c.dur).sum::<Frac>() / whole(n);
                if ![frac(1, 8), frac(1, 4), frac(1, 2), whole(1), whole(2)].contains(&unit)
                    || g.iter().any(|c| (c.dur / unit * whole(2)).d != 1)
                {
                    continue;
                }
                let (a, b) = (g[0].x, g[g.len() - 1].x);
                let off = ((a + b) / 2.0 - x).abs();
                if off <= (0.12 * (b - a)).max(7.0) && best.is_none_or(|b| off < b.0) {
                    best = Some((off, i, j, n));
                }
            }
        }
        picks.extend(best);
    }
    picks.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2, a.3).cmp(&(b.1, b.2, b.3))));
    let mut done: Vec<(usize, usize, i64, i64)> = Vec::new();
    for (_, i, j, n) in picks {
        if let Some(m) = in_time_of(n)
            && done.iter().all(|d| j <= d.0 || d.1 <= i)
        {
            done.push((i, j, n, m));
        }
    }
    let saved: Frac = done
        .iter()
        .map(|&(i, j, n, m)| beats[i..j].iter().map(|c| c.dur).sum::<Frac>() * (whole(1) - frac(m, n)))
        .sum();
    if total - saved != want {
        return; // the numbers don't explain the bar: change nothing
    }
    for (i, j, n, m) in done {
        for c in &mut bar.beats[i..j] {
            c.drawn = Some(c.dur);
            c.group = Some((n, m));
            c.dur = c.dur * frac(m, n);
        }
    }
}

/// The dots of a repeat left and right of the bar line at columns s..e.
pub fn repeat_dots(pg: &mut Page, s: i32, e: i32) -> (bool, bool) {
    let mid = (pg.yi[0] + pg.yi[pg.yi.len() - 1]) as f64 / 2.0;
    let mut side = |a: i32, b: i32| {
        if a < 0 || b > pg.ink.w as i32 {
            return false;
        }
        for off in [SP, SP / 2.0] {
            let dot = |y: f64| {
                let y = px(y);
                let z = |x| Zone::new(pg.size(), (y - 5, y + 6), x, |y, x| pg.ink.at(y, x) > 110);
                let only = |v: Vec<usize>, least: usize| {
                    let r: Vec<_> = runs_of(&v).into_iter().filter(|q| q.1 - q.0 >= least).collect();
                    match r[..] {
                        [(p, q)] if (3..=7).contains(&(q - p)) => Some((p as i32, q as i32)),
                        _ => None,
                    }
                };
                let (p, q) = only(z((a, b)).cols(), 2)?;
                let (p, q) = (a + p, a + q);
                let (r0, r1) = only(z((p, q)).rows(), 3)?;
                let full = Zone::new(pg.size(), (y - 5 + r0, y - 5 + r1), (p, q), |y, x| {
                    pg.ink.at(y, x) > 110
                });
                (full.sum() as f64 >= 0.55 * full.area() as f64).then_some((p, q, y))
            };
            if let (Some(u), Some(v)) = (dot(mid - off), dot(mid + off))
                && (u.0 - v.0).abs() <= 1
            {
                for (p, q, y) in [u, v] {
                    pg.erase.fill(y - 6, y + 7, p - 1, q + 1, true);
                }
                return true;
            }
        }
        false
    };
    (side(s - 12, s - 1), side(e + 1, e + 12))
}

/// Brackets over the bars: first and last column, and the numbers in them (none: not readable).
pub fn endings(g: &Glyphs, pg: &Page, edges: &[f64]) -> Vec<(usize, usize, BTreeSet<u32>)> {
    let (top, size) = (pg.yi[0], pg.size());
    let on = |y: usize, x: usize| pg.ink.at(y, x) > 100;
    let mut out: Vec<(usize, usize, BTreeSet<u32>)> = Vec::new();
    for y in (top - 50).max(0)..top - 4 {
        for (s, e) in runs((0..pg.ink.w).map(|x| on(y as usize, x))) {
            let si = s as i32;
            if e - s < 45
                || !edges.iter().any(|x| (s as f64 - x).abs() <= 7.0)
                || out.iter().any(|o| o.0.abs_diff(s) < 8)
            {
                continue;
            }
            let hook = Zone::new(size, (y, (y + 12).min(top - 4)), (si - 1, si + 3), on).rows();
            let down = hook.iter().filter(|c| **c > 0).count();
            if hook.len() < 7 || (down as f64) < 0.8 * hook.len() as f64 {
                continue;
            }
            let rows = (y + 3, (y + 22).min(top - 4));
            let mut nums = BTreeSet::new();
            for (p, q) in runs_of(&Zone::new(size, rows, (si + 4, si + 44), on).cols()) {
                let (l, r) = (si + 4 + p as i32, si + 4 + q as i32);
                let v = Zone::new(size, rows, (l, r), on).rows();
                let (Some(a), Some(b)) = (v.iter().position(|c| *c > 0), v.iter().rposition(|c| *c > 0))
                else {
                    continue;
                };
                if q - p >= 3 && b - a >= 6 {
                    nums.extend(g.small_number(pg.ink, (rows.0 + a as i32, rows.0 + b as i32 + 1, l, r)));
                }
            }
            out.push((s, e, nums));
        }
    }
    out
}
