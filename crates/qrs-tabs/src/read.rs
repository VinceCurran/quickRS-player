//! From a picture of a page to bars: the staves on it, then each staff's frets, rhythm, rests, ties and bar lines.
//!
//! Reads frets, X (muted) notes, ghost notes in brackets, staccato dots, bar lines, beamed and flagged rhythms, dotted
//! notes, rests, ties, the tempo mark, and what marks.rs adds. Not vibrato, palm mutes, harmonics, jumps such as D.S.
//! al Coda, lyrics or section names. A bar that holds something unread, or whose rhythm doesn't add up, says so.

use std::collections::BTreeSet;

use crate::bars::{Bar, Beat, Note, Signs, frac, whole};
use crate::glyphs::{Glyphs, Hit};
use crate::img::{Gray, How, Mask, Zone, resize, runs, runs_of, span};
use crate::marks::{self, Page, SP};

/// Blank margin added on the left of each staff.
const LEFT: usize = 20;

/// One staff cut out of its page and scaled so its strings are `SP` apart.
pub struct Staff {
    pub pic: Gray,
    /// The row of the top line.
    pub y0: f64,
    pub strings: usize,
}

/// Groups of 4-7 evenly spaced long horizontal lines: the row of each line.
fn find_staves(a: &Gray) -> Vec<Vec<f64>> {
    let dark = |y: usize, x: usize| a.at(y, x) < 215;
    let need = (a.w as f64 * 0.02).max(20.0);
    // count only pixels in unbroken horizontal strokes, so rows of digits don't look like lines
    let k = (a.w / 160).max(7);
    let strokes: Vec<usize> = (0..a.h)
        .map(|y| {
            runs((0..a.w).map(|x| dark(y, x)))
                .iter()
                .map(|r| (r.1 - r.0 + 1).saturating_sub(k))
                .sum()
        })
        .collect();
    // next to a string line, short strokes are rests and tie curves
    let is_line = |y: usize| {
        let near = strokes[y.saturating_sub(8)..(y + 9).min(a.h)].iter().max();
        strokes[y] as f64 > need && strokes[y] as f64 > 0.35 * *near.unwrap_or(&0) as f64
    };
    let ys: Vec<f64> = runs((0..a.h).map(is_line))
        .into_iter()
        .filter(|r| (r.1 - r.0) as f64 <= (a.w as f64 / 500.0).max(3.0))
        .map(|r| (r.0 + r.1 - 1) as f64 / 2.0)
        .collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i + 3 < ys.len() {
        let mut best: Option<Vec<f64>> = None;
        for j in i + 1..(i + 3).min(ys.len()) {
            if ys[j] - ys[i] < 6.0 {
                continue;
            }
            let mut g = vec![ys[i], ys[j]];
            for &y in &ys[j + 1..] {
                let last = g[g.len() - 1];
                let step = (last - g[0]) / (g.len() - 1) as f64;
                if (y - last - step).abs() <= (0.09 * step).max(1.3) {
                    g.push(y);
                } else if y > last + 1.3 * step {
                    break;
                }
            }
            if (4..=7).contains(&g.len()) && best.as_ref().is_none_or(|b| g.len() > b.len()) {
                best = Some(g);
            }
        }
        // real string lines all start and stop at the same place; lines of text don't
        let square = best.filter(|g| {
            let ends: Vec<(i32, i32)> = g
                .iter()
                .map(|y| {
                    let y = *y as i32;
                    let c = Zone::new((a.h, a.w), (y - 1, y + 3), (0, a.w as i32), dark).cols();
                    let at = |i: Option<usize>| i.unwrap_or(0) as i32;
                    (
                        at(c.iter().position(|c| *c > 0)),
                        at(c.iter().rposition(|c| *c > 0)),
                    )
                })
                .collect();
            let (lo, hi) = (ends.iter().map(|e| e.0), ends.iter().map(|e| e.1));
            let (lo0, lo1) = (lo.clone().min().unwrap_or(0), lo.max().unwrap_or(0));
            let (hi0, hi1) = (hi.clone().min().unwrap_or(0), hi.max().unwrap_or(0));
            lo1 - lo0 <= 12 && hi1 - hi0 <= 12 && hi0 - lo1 >= 90
        });
        match square {
            Some(g) => {
                let last = g[g.len() - 1];
                i = ys.iter().position(|y| *y > last).unwrap_or(ys.len());
                out.push(g);
            }
            None => i += 1,
        }
    }
    out
}

pub fn has_staff(a: &Gray) -> bool {
    !find_staves(a).is_empty()
}

/// The staves of a page, top to bottom. `want`: how many strings the tab has, when known.
pub fn staves(page: &Gray, want: Option<usize>) -> Vec<Staff> {
    let mut found = find_staves(page);
    let mut a = page.clone();
    if let (Some(want), Some(g)) = (want, found.last_mut())
        && g.len() + 1 == want
    {
        let step = (g[g.len() - 1] - g[0]) / (g.len() - 1) as f64;
        let y = (g[g.len() - 1] + step).round_ties_even() as usize;
        if y + 2 >= a.h && y <= a.h + 3 {
            // the page cut off the bottom string: draw it again
            let last = a.row(a.h - 1).to_vec();
            while a.h < y + 2 {
                a.px.extend_from_slice(&last);
                a.h += 1;
            }
            let line = a.row(g[0].round_ties_even() as usize);
            let from = line.iter().position(|v| *v < 215).unwrap_or(0);
            let to = line.iter().rposition(|v| *v < 215).unwrap_or(0);
            a.row_mut(y)[from..=to].fill(120);
            g.push(y as f64);
        }
    }
    let mut out = Vec::new();
    for (k, g) in found.iter().enumerate() {
        let (first, last) = (g[0], g[g.len() - 1]);
        let step = (last - first) / (g.len() - 1) as f64;
        let mut top = (first - 4.2 * step).max(0.0) as i32;
        if k > 0 {
            let above = &found[k - 1];
            top = (above[above.len() - 1] + 2.9 * step).max(first - 4.2 * step) as i32;
        }
        let bot = (a.h as i32).min((last + 4.6 * step) as i32);
        let mut scale = SP / step;
        let mut cut = a.crop(top, bot, 0, a.w as i32);
        if (scale - 1.0).abs() > 0.01 {
            let to = |v: usize| (v as f64 * scale).round_ties_even() as usize;
            cut = resize(&cut, to(cut.w), to(cut.h), How::Lanczos);
        } else {
            scale = 1.0;
        }
        let pad = 45;
        let mut pic = Gray::new(cut.w + LEFT + 20, cut.h + pad + 60, 255);
        for y in 0..cut.h {
            pic.row_mut(y + pad)[LEFT..LEFT + cut.w].copy_from_slice(cut.row(y));
        }
        out.push(Staff {
            pic,
            y0: (first - top as f64 + 0.5) * scale - 0.5 + pad as f64,
            strings: g.len(),
        });
    }
    out
}

struct RestAt {
    x: f64,
    /// None: a whole bar.
    len: Option<crate::bars::Frac>,
    rows: (i32, i32),
    cols: (i32, i32),
}

/// Rests in what remains inside the staff.
fn find_rests(g: &Glyphs, left: &Mask, clean: &Gray, yi: &[i32]) -> Vec<RestAt> {
    let mut out = Vec::new();
    let size = (left.h, left.w);
    let (r0, r1) = (yi[0] + 3, yi[yi.len() - 1] - 2);
    let on = |y: usize, x: usize| left.at(y, x);
    for (s, e) in runs_of(&Zone::new(size, (r0, r1), (0, left.w as i32), on).cols()) {
        let (w, s, e) = (e - s, s as i32, e as i32);
        if !(4..=18).contains(&w) {
            continue;
        }
        let rows = Zone::new(size, (r0, r1), (s, e), on).rows();
        let (Some(a), Some(b)) = (
            rows.iter().position(|c| *c > 0),
            rows.iter().rposition(|c| *c > 0),
        ) else {
            continue;
        };
        let (a, b) = (r0 + a as i32, r0 + b as i32 + 1);
        let (h, x) = (b - a, (s + e - 1) as f64 / 2.0);
        let (rows, cols) = ((a, b), (s, e));
        let z = Zone::new(size, rows, cols, on);
        if h <= 8 && w >= 8 && z.sum() as f64 > 0.75 * z.area() as f64 {
            let y = yi
                .iter()
                .copied()
                .min_by_key(|q| (b - q).abs().min((a - q).abs()));
            // a half rest sits on its line, a whole rest hangs under it
            let half = y.is_some_and(|y| (b - y).abs() < (a - y).abs());
            out.push(RestAt {
                x,
                len: half.then_some(whole(2)),
                rows,
                cols,
            });
        } else if h >= 12
            && let Some(d) = g.rest(&clean.crop(a, b, s, e))
        {
            out.push(RestAt {
                x,
                len: Some(d),
                rows,
                cols,
            });
        }
    }
    out
}

/// The notes on one string: (column, the reading).
fn read_string(g: &'static Glyphs, clean: &Gray, y: i32, stems: &[f64]) -> Vec<(i32, Hit)> {
    let size = (clean.h, clean.w);
    let ink = Zone::new(size, (y - 5, y + 6), (0, clean.w as i32), |y, x| {
        clean.at(y, x) > 90
    })
    .cols();
    // try stems first: every stemmed note is centred on its stem
    let mut xs: BTreeSet<i32> = stems.iter().map(|x| x.round_ties_even() as i32).collect();
    for (s, e) in runs_of(&ink) {
        if e - s <= 11 {
            xs.insert(((s + e - 1) as f64 / 2.0).round_ties_even() as i32);
        } else {
            xs.extend((s as i32 + 3..e as i32 - 2).step_by(2));
        }
    }
    let mut hits: Vec<(i32, Hit)> = xs
        .into_iter()
        .filter(|x| (8..=clean.w as i32 - 9).contains(x))
        .filter_map(|x| Some((x, g.fret(clean, x, y)?)))
        .filter(|h| h.1.score >= 0.80)
        .collect();
    // a clear '12' beats the '1' and '2' in it
    let two = |h: &Hit| h.text.len() == 2;
    let clear = |h: &Hit| two(h) && h.score > 0.87;
    hits.sort_by(|a, b| {
        clear(&b.1)
            .cmp(&clear(&a.1))
            .then(b.1.score.total_cmp(&a.1.score))
    });
    let mut keep: Vec<(i32, Hit)> = Vec::new();
    for h in hits {
        let room = |k: &Hit| if two(k) || two(&h.1) { 12 } else { 5 };
        if keep.iter().all(|k| (h.0 - k.0).abs() > room(&k.1)) {
            keep.push(h);
        }
    }
    keep.sort_by_key(|h| h.0);
    keep
}

fn mean(n: usize, of: usize) -> f64 {
    n as f64 / of.max(1) as f64
}

/// How long a beat lasts, by its stem, beams, flag and dot under the staff.
fn read_length(ink: &Gray, bot: i32, c: &Beat) -> crate::bars::Frac {
    let size = (ink.h, ink.w);
    let zone = |y: (i32, i32), x: (i32, i32), level: u8| {
        Zone::new(size, (bot + y.0, bot + y.1), x, move |y, x| ink.at(y, x) > level)
    };
    if !c.stem {
        return whole(4);
    }
    let (sx, right) = (c.x as i32, c.x.ceil() as i32);
    if c.half {
        let dot = zone((24, 38), (sx + 4, sx + 14), 120).dot(30);
        return whole(if dot { 3 } else { 2 });
    }
    let beams = |p: i32, q: i32| {
        let z = zone((12, 42), (p, q), 120);
        let full = z.x1 - z.x0;
        runs(z.rows().iter().map(|c| *c == full))
            .iter()
            .filter(|r| r.1 - r.0 >= 2)
            .count()
    };
    let n = beams(sx + 3, sx + 7).max(beams(right - 6, right - 2));
    let long = runs_of(&zone((10, 42), (sx, right + 1), 40).rows())
        .iter()
        .map(|r| r.1 - r.0)
        .max()
        .unwrap_or(0);
    let mut d = frac(1, 1 << n);
    if n == 0 {
        if long < 22 {
            d = whole(2);
        }
        let flag = zone((10, 42), (sx + 3, sx + 9), 60);
        if flag.sum() > 14 && flag.rows().iter().filter(|c| **c > 0).count() > 7 {
            let tails = (4..8)
                .map(|k| {
                    runs_of(&zone((10, 42), (sx + k, sx + k + 1), 60).rows())
                        .iter()
                        .filter(|r| r.1 - r.0 >= 2)
                        .count()
                })
                .max()
                .unwrap_or(0);
            d = frac(1, 1 << tails.clamp(1, 3));
        }
    }
    let at = if n > 0 || d >= whole(1) { (4, 14) } else { (14, 23) };
    if zone((10, 22), (sx + at.0, sx + at.1), 120).dot(30) {
        d = d * frac(3, 2);
    }
    d
}

/// The beats per minute of a '= NN' above the staff.
fn read_tempo(g: &Glyphs, ink: &Gray, top: i32) -> Option<u32> {
    let y0 = (top - 30).max(0);
    let zone = |x: (i32, i32), level: u8| {
        Zone::new((ink.h, ink.w), (y0, top - 6), x, move |y, x| ink.at(y, x) > level)
    };
    for (s, e) in runs_of(&zone((0, ink.w as i32), 120).cols()) {
        if !(5..=12).contains(&(e - s)) {
            continue;
        }
        let w = e - s;
        let (s, e) = (s as i32, e as i32);
        let z = zone((s, e), 100).rows();
        let rows = runs(z.iter().map(|c| mean(*c, w) > 0.8));
        if let [a, b] = rows[..]
            && a.1 - a.0 <= 3
            && b.1 - b.0 <= 3
            && z.iter().filter(|c| **c > 0).count() <= 8
        {
            let y = y0 + ((a.0 + b.1) / 2) as i32;
            return g.number(ink, (y - 8, y + 9, e + 1, e + 42));
        }
    }
    None
}

/// The bars of one staff, and the tempo when it's marked over it.
pub fn read_staff(g: &'static Glyphs, staff: &Staff) -> (Vec<Bar>, Option<u32>) {
    let n = staff.strings;
    let ink = staff.pic.inverted();
    let (w, h) = (ink.w, ink.h);
    let (wi, hi) = (w as i32, h as i32);
    let size = (h, w);
    let yi: Vec<i32> = (0..n)
        .map(|i| (staff.y0 + SP * i as f64).round_ties_even() as i32)
        .collect();
    let (top, bot) = (yi[0], yi[n - 1]);
    let over = |y: (i32, i32), x: (i32, i32), level: u8| {
        Zone::new(size, y, x, {
            let ink = &ink;
            move |y, x| ink.at(y, x) > level
        })
    };
    // bar lines: dark from top line to bottom line
    let tall = (bot - top - 1) as usize;
    let solid = over((top + 1, bot), (0, wi), 60).cols();
    let mut lines: Vec<(i32, i32)> = Vec::new();
    for (s, e) in runs(solid.iter().map(|c| mean(*c, tall) > 0.97)) {
        let (s, e) = (s as i32, e as i32);
        match lines.last_mut() {
            Some(l) if s - l.1 < 9 => l.1 = e,
            _ => lines.push((s, e)),
        }
    }
    // erase the string lines, then look for glyphs on each string
    let mut clean = ink.clone();
    for &y in &yi {
        for x in 0..w {
            // a string line's pixel has light pixels 3 and 4 rows above and below
            if [-4, -3, 3, 4].iter().all(|d| ink.at((y + d) as usize, x) < 25) {
                for r in y - 2..y + 3 {
                    clean.px[r as usize * w + x] = 0;
                }
            }
        }
    }
    for &(s, e) in &lines {
        let (x0, x1) = span(s - 1, e + 1, w);
        for y in top - 2..bot + 3 {
            clean.row_mut(y as usize)[x0..x1].fill(0);
        }
    }
    // stems: thin verticals below the staff
    let middle = |r: (usize, usize)| (r.0 + r.1 - 1) as f64 / 2.0;
    let under = |a: i32, b: i32, level| over((bot + a, bot + b), (0, wi), level).cols();
    let stems: Vec<f64> = runs(under(11, 25, 40).iter().map(|c| *c == 14))
        .into_iter()
        .filter(|r| r.1 - r.0 <= 3)
        .map(middle)
        .collect();
    // half notes have only the lower half of a stem
    let (low, high) = (under(28, 36, 40), under(11, 22, 39));
    let halves: Vec<f64> = runs((0..w).map(|x| low[x] == 8 && high[x] == 0))
        .into_iter()
        .filter(|&(s, e)| {
            let (s, e) = (s as i32, e as i32);
            e - s <= 2
                && !over((bot + 28, bot + 36), (s - 5, s - 1), 60).any()
                && !over((bot + 28, bot + 36), (e + 1, e + 4), 60).any()
        })
        .map(middle)
        .filter(|x| stems.iter().all(|q| (x - q).abs() > 6.0))
        .collect();
    // group what's on the strings into beats
    let mut cols: Vec<Beat> = Vec::new();
    for (xs, half) in [(&stems, false), (&halves, true)] {
        cols.extend(xs.iter().map(|x| Beat {
            stem: true,
            half,
            ..Beat::at(*x)
        }));
    }
    let on_stem: Vec<f64> = stems.iter().chain(&halves).copied().collect();
    let mut note_at: Vec<(usize, i32)> = Vec::new(); // (line, column) of every note
    for (line, &y) in yi.iter().enumerate() {
        for (x, hit) in read_string(g, &clean, y, &on_stem) {
            let x = x as f64;
            let near = (0..cols.len())
                .min_by(|a, b| (cols[*a].x - x).abs().total_cmp(&(cols[*b].x - x).abs()))
                .filter(|c| (cols[*c].x - x).abs() <= 5.0);
            let c = near.unwrap_or_else(|| {
                cols.push(Beat::at(x));
                cols.len() - 1
            });
            note_at.push((line, x as i32));
            cols[c].notes.push(Note {
                line,
                fret: hit.text.parse().ok(),
                lead: hit.lead,
                signs: Signs::default(),
            });
        }
    }
    // the curl of a flag can look like a second stem; lyrics can look like half notes
    let noted: Vec<f64> = cols.iter().filter(|c| !c.notes.is_empty()).map(|c| c.x).collect();
    cols.retain(|c| {
        !c.notes.is_empty() || !(c.half || noted.iter().any(|x| 0.0 < c.x - x && c.x - x < 14.0))
    });
    cols.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut used = Mask::new(w, h);
    used.fill(0, hi, 0, LEFT as i32, true);
    for c in &mut cols {
        let x = c.x.round_ties_even() as i32;
        for t in &c.notes {
            used.fill(yi[t.line] - 8, yi[t.line] + 9, x - 9, x + 10, true);
            if t.lead < 0.03 {
                let f = t.fret.map_or("X".to_string(), |f| f.to_string());
                c.warn.push(format!("unsure fret {f} on string {}", t.line + 1));
            }
        }
        let on = c.notes.iter().map(|t| t.line);
        if let (Some(a), Some(b)) = (on.clone().min(), on.max()) {
            // brackets
            let (r0, r1) = (yi[a] - 5, yi[b] + 6);
            let side = |p: i32, q: i32| {
                let z = Zone::new(size, (r0, r1), (p, q), |y, x| clean.at(y, x) > 50).rows();
                q > p && mean(z.iter().filter(|c| **c > 0).count(), z.len()) > 0.75
            };
            c.ghost = side(x - 17, x - 7) && side(x + 8, x + 18);
            if c.ghost {
                used.fill(r0 - 7, r1 + 7, x - 19, x + 20, true);
            }
            // a staccato dot just above the staff
            let rows = (top - 9, top - 2);
            c.stacc = a > 0
                && (3..=16).contains(&over(rows, (x - 3, x + 5), 110).sum())
                && !over(rows, (x - 7, x - 4), 110).any()
                && !over(rows, (x + 6, x + 9), 110).any();
        }
        c.dur = read_length(&ink, bot, c);
        c.bracket = c.ghost;
    }
    // brackets, stems and glyphs aside, what ink is left inside the staff?
    let mut pg = Page::new(&ink, &clean, &yi, &used);
    let dots: Vec<(bool, bool)> = lines
        .iter()
        .map(|l| marks::repeat_dots(&mut pg, l.0, l.1))
        .collect();
    let lost = marks::bends(g, &mut pg, &mut cols);
    marks::slides_and_slurs(&mut pg, &mut cols);
    used.add(&pg.erase);
    let mut left = Mask::new(w, h);
    for y in (top - 3).max(0) as usize..(bot + 4) as usize {
        for x in 0..w {
            left.on[y * w + x] = clean.at(y, x) > 110 && !used.at(y, x);
        }
    }
    let unclaimed = left.clone();
    for r in find_rests(g, &left, &clean, &yi) {
        let ((a, b), (s, e)) = (r.rows, r.cols);
        left.fill(a - 1, b + 1, s - 1, e + 1, false);
        let mut len = r.len;
        if let Some(d) = len {
            let dot = Zone::new(size, (a - 2, b + 2), (e + 1, e + 9), |y, x| left.at(y, x)).rows();
            if (4..=25).contains(&dot.iter().sum::<usize>()) && dot.iter().filter(|c| **c > 0).count() <= 6 {
                len = Some(d * frac(3, 2));
                left.fill(a - 2, b + 2, e + 1, e + 9, false);
            }
        }
        cols.push(Beat {
            rest: true,
            whole: len.is_none(),
            dur: len.unwrap_or(whole(4)),
            ..Beat::at(r.x)
        });
    }
    cols.sort_by(|a, b| a.x.total_cmp(&b.x));
    // ties: curves that run all the way from the beat before (at the start of a line only their ends show)
    let arcs = |x: (i32, i32)| {
        Zone::new(size, (top - 9, bot + 14), x, {
            let (clean, used) = (&clean, &used);
            move |y, x| clean.at(y, x) > 45 && !used.at(y, x)
        })
    };
    let covered = |z: &[usize]| mean(z.iter().filter(|c| **c > 0).count(), z.len());
    for i in 0..cols.len() {
        let c = &cols[i];
        if c.rest || !(c.ghost || c.notes.is_empty()) {
            continue;
        }
        let x = c.x as i32;
        let mut tie = false;
        match i.checked_sub(1).map(|b| &cols[b]) {
            None => {
                let l = LEFT as i32 + 2;
                tie = arcs((l.max(x - 19), x - 8)).any()
                    || Zone::new(size, (0, hi), (l, x - 12), |y, x| clean.at(y, x) > 60).any();
            }
            Some(b) if !b.rest => {
                let p = b.x as i32 + if b.bracket { 20 } else { 11 };
                let q = x - if c.ghost { 20 } else { 4 };
                tie = q > p + 1 && covered(&arcs((p, q)).cols()) > 0.55;
                if tie {
                    left.fill(0, hi, p - 4, q + 5, false);
                }
            }
            _ => {}
        }
        let c = &mut cols[i];
        c.tie = tie;
        if tie {
            c.ghost = false;
            left.fill(0, hi, x - 22, x - 6, false);
        } else if c.notes.is_empty() {
            c.warn.push("stem without a readable note".into());
        }
    }
    // curves leaving the last beat of the line
    if let Some(c) = cols.last().filter(|c| !c.rest) {
        let x = c.x as i32;
        let tail = arcs((x + 11, wi - 26)).cols();
        if tail.len() > 8 && covered(&tail) > 0.7 {
            left.fill(0, hi, x + 6, wi, false);
        }
    }
    for i in 0..w * h {
        let gone = used.on[i] || (unclaimed.on[i] && !left.on[i]);
        pg.free.px[i] = if gone { 0 } else { clean.px[i] };
    }
    pg.hidden.add(&used);
    marks::stubs(&mut pg, &mut cols);
    left.take(&pg.erase);
    // cut into bars
    let mut edges: Vec<f64> = lines.iter().map(|l| (l.0 + l.1) as f64 / 2.0).collect();
    let strung: Vec<bool> = (0..w)
        .map(|x| {
            let on = |y: &&i32| (*y - 1..*y + 2).any(|y| ink.at(y as usize, x) > 25);
            yi.iter().filter(on).count() + 1 >= n
        })
        .collect();
    let first = strung.iter().position(|s| *s).unwrap_or(0) as f64;
    // a line may stop at the page edge without a bar line: end it where the string lines end
    let end = strung.iter().rposition(|s| *s).unwrap_or(0) as f64;
    if edges.first().is_none_or(|e| *e > first + 8.0) {
        edges.insert(0, first);
    }
    let open = end - edges[edges.len() - 1] > 12.0;
    if open {
        edges.push(end);
    }
    let groups = marks::group_numbers(g, &pg);
    let endings = marks::endings(g, &pg, &edges);
    let mut out: Vec<Bar> = Vec::new();
    for e in edges.windows(2) {
        let (p, q) = (e[0], e[1]);
        let (l, r) = (p as i32 + 3, q as i32 - 2);
        let rest_of = |x: i32| Zone::new(size, (0, hi), (x, r), |y, x| left.at(y, x));
        let within = |x: f64| p < x && x < q;
        let mut b = Bar::default();
        let beats: Vec<Beat> = cols.iter().filter(|c| within(c.x)).cloned().collect();
        if beats.is_empty() {
            let (x0, x1) = span(l, r, w);
            let wide = (top..bot)
                .flat_map(|y| runs((x0..x1).map(|x| left.at(y as usize, x)).collect::<Vec<_>>()))
                .map(|r| r.1 - r.0)
                .max()
                .unwrap_or(0) as f64;
            if wide > (0.5 * (q - p)).max(30.0) {
                // a thick horizontal bar: several bars' rest
                let m = ((p + q) / 2.0) as i32;
                let n = g
                    .number(&ink, (top - 25, top - 3, m - 16, m + 16))
                    .filter(|n| *n < 1000);
                b.rest = n.unwrap_or(1).max(1) as usize;
                b.warn.push(match n {
                    Some(n) => format!("multi-bar rest read as {n} bars"),
                    None => "multi-bar rest, length NOT readable".into(),
                });
            } else if q - p > if open && q == end { 90.0 } else { 40.0 } {
                b.rest = 1;
                if rest_of(l).sum() > 12 {
                    b.warn.push("bar without notes, taken as a rest".into());
                }
            } else {
                continue;
            }
        } else {
            // ink before the first beat is a clef or time signature, not an unread mark
            let fx = ((beats[0].x - p) as i32 - 12).max(0);
            let rows = Zone::new(size, (0, hi), (l, (l + fx).min(r)), |y, x| left.at(y, x)).rows();
            if let (Some(a), Some(z)) = (
                rows.iter().position(|c| *c > 0),
                rows.iter().rposition(|c| *c > 0),
            ) {
                b.sig = (z - a) as f64 > 1.8 * SP;
            }
            b.extra = rest_of(l + fx).sum();
            b.beats = beats;
        }
        // tuplet numbers, repeats and endings belong to whole bars
        b.groups = groups.iter().copied().filter(|t| within(t.0)).collect();
        if lost.iter().any(|x| within(*x)) {
            b.warn.push("has an arrow that was not read".into());
        }
        for (&(s, e), &(before, after)) in lines.iter().zip(&dots) {
            let x = (s + e) as f64 / 2.0;
            if after && (x - p).abs() < 1.0 {
                b.start = true;
            }
            if before && (x - q).abs() < 1.0 {
                b.end = Some(g.times_played(&ink, e, top).unwrap_or(2));
            }
        }
        for (s, e, nums) in &endings {
            let (s, e) = (*s as f64, *e as f64);
            if e.min(q) - s.max(p) > 0.5 * (q - p) {
                b.alt = Some(nums.clone());
                b.alt_new = (s - p).abs() <= 7.0;
            }
        }
        out.push(b);
    }
    (out, read_tempo(g, &ink, top))
}
