//! Telling digits, rests and small print by their shape, against drawings of them made once (templates.bin, by
//! tools/tab2gp/bake.py), so no font is needed here.

use std::io::Read;
use std::sync::OnceLock;

use crate::bars::{Frac, frac, whole};
use crate::img::{Gray, How, Zone, alike, resize, runs_of, unit};

/// One drawing: what it is, how tall and wide it was, and its picture.
struct Drawn {
    name: String,
    h: f32,
    w: f32,
    rows: usize,
    px: Vec<u8>,
}

/// Fret numbers of one width, each drawn in a few sizes and places.
pub struct Frets {
    half: usize,
    names: Vec<String>,
    /// How many drawings each number has.
    each: usize,
    /// All of them, one after another, each `unit`.
    all: Vec<f32>,
}

pub struct Rest {
    pub len: Frac,
    h: f64,
    v: Vec<f32>,
}

struct Text {
    name: String,
    ratio: f64,
    v: Vec<f32>,
}

pub struct Glyphs {
    pub frets: [Frets; 2],
    rests: Vec<Rest>,
    /// Serif and music digits, for tempo marks and long rests.
    digits: Vec<Text>,
    words: Vec<Text>,
}

/// The sizes of a bend, in half steps.
const BENDS: [(&str, f64); 10] = [
    ("full", 2.0),
    ("1/2", 1.0),
    ("1/4", 0.5),
    ("3/4", 1.5),
    ("1 1/2", 3.0),
    ("2", 4.0),
    ("1\u{bd}", 3.0),
    ("\u{bd}", 1.0),
    ("\u{bc}", 0.5),
    ("\u{be}", 1.5),
];
const ONE_TO_NINE: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

fn load() -> Glyphs {
    let mut b = Vec::new();
    // (part of the program: it can't be missing or cut short)
    flate2::read::ZlibDecoder::new(&include_bytes!("templates.bin")[..])
        .read_to_end(&mut b)
        .expect("the built-in drawings");
    let mut at = 0;
    let mut next = |n: usize| {
        at += n;
        &b[at - n..at]
    };
    let mut section = || -> Vec<Drawn> {
        let n = u16::from_le_bytes(next(2).try_into().unwrap());
        (0..n)
            .map(|_| {
                let len = next(1)[0] as usize;
                let name = String::from_utf8_lossy(next(len)).into_owned();
                let mut f = || f32::from_le_bytes(next(4).try_into().unwrap());
                let (h, w) = (f(), f());
                let mut u = || u16::from_le_bytes(next(2).try_into().unwrap()) as usize;
                let (rows, cols) = (u(), u());
                Drawn {
                    name,
                    h,
                    w,
                    rows,
                    px: next(rows * cols).to_vec(),
                }
            })
            .collect()
    };
    let mut frets = |half| {
        let s = section();
        let mut names: Vec<String> = s.iter().map(|d| d.name.clone()).collect();
        names.dedup();
        debug_assert!(s.iter().all(|d| d.rows == 15));
        Frets {
            half,
            each: s.len() / names.len(),
            names,
            all: s.iter().flat_map(|d| unit(&d.px)).collect(),
        }
    };
    let frets = [frets(6), frets(10)];
    let text = |s: Vec<Drawn>| -> Vec<Text> {
        s.into_iter()
            .map(|d| Text {
                ratio: (d.w / d.h) as f64,
                v: unit(&d.px),
                name: d.name,
            })
            .collect()
    };
    let rests = section()
        .into_iter()
        .map(|d| Rest {
            len: match d.name.as_str() {
                "1" => whole(1),
                "1/2" => frac(1, 2),
                "1/4" => frac(1, 4),
                _ => frac(1, 8),
            },
            h: d.h as f64,
            v: unit(&d.px),
        })
        .collect();
    let digits = text(section());
    let words = text(section());
    Glyphs {
        frets,
        rests,
        digits,
        words,
    }
}

pub fn glyphs() -> &'static Glyphs {
    static G: OnceLock<Glyphs> = OnceLock::new();
    G.get_or_init(load)
}

/// A fret number read off the page.
#[derive(Clone, Debug)]
pub struct Hit {
    pub score: f32,
    pub text: &'static str,
    /// How far ahead of the runner-up.
    pub lead: f32,
}

/// A box of the page: rows y0..y1, columns x0..x1.
pub type Spot = (i32, i32, i32, i32);

/// The part of `spot` with ink over `level` in it.
fn trimmed(ink: &Gray, (y0, y1, x0, x1): Spot, level: u8) -> Option<(Gray, usize, usize)> {
    let z = Zone::new((ink.h, ink.w), (y0, y1), (x0, x1), |y, x| ink.at(y, x) > level);
    let ends = |v: &[usize]| {
        let a = v.iter().position(|c| *c > 0)?;
        let b = v.iter().rposition(|c| *c > 0)? + 1;
        Some((a, b, v[a..b].iter().filter(|c| **c > 0).count()))
    };
    let (a, b, rows) = ends(&z.rows())?;
    let (c, d, cols) = ends(&z.cols())?;
    let (y, x) = (z.y0 as i32, z.x0 as i32);
    Some((
        ink.crop(y + a as i32, y + b as i32, x + c as i32, x + d as i32),
        rows,
        cols,
    ))
}

impl Glyphs {
    /// The best fret centred near (x, y).
    pub fn fret(&'static self, ink: &Gray, x: i32, y: i32) -> Option<Hit> {
        if x < 10 || x + 11 > ink.w as i32 || y < 8 || y + 9 > ink.h as i32 {
            return None;
        }
        let col: Vec<bool> = (x - 10..x + 11)
            .map(|x| (y - 5..y + 6).any(|y| ink.at(y as usize, x as usize) > 90))
            .collect();
        if !col[7..14].contains(&true) {
            return None;
        }
        let mut best: Option<Hit> = None;
        for f in &self.frets {
            // two digits only where there is ink well out on both sides
            if f.half == 10 && !(col[2..7].contains(&true) && col[14..19].contains(&true)) {
                continue;
            }
            let half = f.half as i32;
            let size = 15 * (2 * f.half + 1);
            let mut wins: Vec<Vec<f32>> = Vec::with_capacity(9);
            for dy in -1..2 {
                for dx in -1..2 {
                    let (l, r) = (x + dx - half, x + dx + half + 1);
                    if l < 0 || r > ink.w as i32 {
                        continue;
                    }
                    let w = ink.crop(y + dy - 7, y + dy + 8, l, r);
                    let mean = w.px.iter().map(|v| *v as f64).sum::<f64>() / size as f64;
                    let len = w.px.iter().map(|v| (*v as f64 - mean).powi(2)).sum::<f64>();
                    if len > 150.0 * 150.0 {
                        wins.push(unit(&w.px));
                    }
                }
            }
            if wins.is_empty() {
                continue;
            }
            let (mut top, mut second, mut at) = (f32::MIN, f32::MIN, 0);
            for (k, drawn) in f.all.chunks_exact(size * f.each).enumerate() {
                let s = drawn
                    .chunks_exact(size)
                    .flat_map(|d| wins.iter().map(move |w| alike(d, w)))
                    .fold(f32::MIN, f32::max);
                if s > top {
                    (second, top, at) = (top, s, k);
                } else if s > second {
                    second = s;
                }
            }
            if best.as_ref().is_none_or(|b| top > b.score) {
                best = Some(Hit {
                    score: top,
                    text: &f.names[at],
                    lead: top - second,
                });
            }
        }
        best
    }

    /// Which rest this is: `m` is the ink of its box.
    pub fn rest(&self, m: &Gray) -> Option<Frac> {
        let how = if m.h > 24 { How::Box } else { How::Bilinear };
        let v = unit(&resize(m, 12, 24, how).px);
        self.rests
            .iter()
            .map(|r| {
                let size = (m.h as f64 / r.h).ln().abs();
                (alike(&v, &r.v) as f64 - 1.2 * size, r.len)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|b| b.0 > 0.45)
            .map(|b| b.1)
    }

    /// The bold serif digits of a tempo mark, or the big ones over a long rest.
    pub fn number(&self, ink: &Gray, (y0, y1, x0, x1): Spot) -> Option<u32> {
        let z = Zone::new((ink.h, ink.w), (y0, y1), (x0, x1), |y, x| ink.at(y, x) > 90);
        let mut out: Option<u32> = None;
        for (a, b) in runs_of(&z.cols()) {
            if b - a < 3 {
                continue;
            }
            let x = z.x0 as i32;
            let (m, _, _) = trimmed(ink, (y0, y1, x + a as i32, x + b as i32), 90)?;
            let ratio = m.w as f64 / m.h as f64;
            let v = unit(&resize(&m, 16, 24, How::Bilinear).px);
            let best = self
                .digits
                .iter()
                .map(|t| (alike(&v, &t.v) as f64 - 0.3 * (ratio - t.ratio).abs(), &t.name))
                .max_by(|a, b| a.0.total_cmp(&b.0))?;
            if best.0 < 0.55 {
                return None;
            }
            out = Some(
                out.unwrap_or(0)
                    .checked_mul(10)?
                    .checked_add(best.1.parse().ok()?)?,
            );
        }
        out
    }

    /// Which of `words` is printed in `spot`. `sure`: only when it's well ahead of the others.
    pub fn word(&self, ink: &Gray, spot: Spot, words: &[&str], need: f64, sure: bool) -> Option<&str> {
        let (m, rows, cols) = trimmed(ink, spot, 90)?;
        if rows < 5 || cols < 2 {
            return None;
        }
        let v = unit(&resize(&m, 32, 16, How::Bilinear).px);
        let ratio = m.w as f64 / m.h as f64;
        let mut best: Vec<(f64, &str)> = Vec::new();
        for t in self.words.iter().filter(|t| words.contains(&t.name.as_str())) {
            let s = alike(&v, &t.v) as f64 - 0.6 * (ratio / t.ratio).ln().abs();
            match best.iter_mut().find(|b| b.1 == t.name) {
                Some(b) => b.0 = b.0.max(s),
                None => best.push((s, &t.name)),
            }
        }
        best.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (top, lead) = (best[0].0, best[0].0 - best.get(1).map_or(-9.0, |b| b.0));
        // small print is blurred: far ahead is good too
        let ok = if sure {
            (top >= need && lead > 0.03) || (top >= 0.55 && lead > 0.12)
        } else {
            top >= need
        };
        ok.then_some(best[0].1)
    }

    pub fn small_number(&self, ink: &Gray, spot: Spot) -> Option<u32> {
        self.word(ink, spot, &ONE_TO_NINE, 0.72, true)?.parse().ok()
    }

    /// A digit that something else will check: taken when it's only likely.
    pub fn likely_number(&self, ink: &Gray, spot: Spot) -> Option<i64> {
        self.word(ink, spot, &ONE_TO_NINE, 0.5, false)?.parse().ok()
    }

    /// The text just over a bend arrow, in half steps.
    pub fn bend_size(&self, ink: &Gray, x: f64, tip: i32) -> Option<f64> {
        let x = x.round_ties_even() as i32;
        let y = (tip - 20).max(0);
        let on = |y: usize, x: usize| ink.at(y, x) > 100;
        let size = (ink.h, ink.w);
        let near = Zone::new(size, (y, tip - 1), (x - 12, x + 13), on);
        let (a, b) = runs_of(&near.rows())
            .into_iter()
            .rfind(|r| r.1 - r.0 >= 5)
            .map(|r| (y + r.0 as i32, y + r.1 as i32))?;
        let cols: Vec<bool> = Zone::new(size, (a, b), (0, ink.w as i32), on)
            .cols()
            .iter()
            .map(|c| *c > 0)
            .collect();
        let from = (x - 12).max(0);
        let mid = (from..(x + 13).min(ink.w as i32))
            .filter(|c| cols[*c as usize])
            .min_by_key(|c| (c - from - 12).abs())? as usize;
        let (mut s, mut e) = (mid, mid);
        while s > 0 && cols[s.saturating_sub(9)..s].contains(&true) {
            s -= 1;
        }
        while e + 1 < cols.len() && cols[e + 1..(e + 10).min(cols.len())].contains(&true) {
            e += 1;
        }
        if e - s > 40 {
            return None;
        }
        let names = BENDS.map(|b| b.0);
        let w = self.word(ink, (a, b, s as i32, e as i32 + 1), &names, 0.62, true)?;
        BENDS.iter().find(|b| b.0 == w).map(|b| b.1)
    }

    /// 'x3' or '3x' over a repeat's bar line.
    pub fn times_played(&self, ink: &Gray, x: i32, top: i32) -> Option<u32> {
        let (y0, x0) = ((top - 26).max(0), (x - 34).max(0));
        let size = (ink.h, ink.w);
        let on = |y: usize, x: usize| ink.at(y, x) > 110;
        let cols = Zone::new(size, (y0, top - 3), (x0, x + 14), on).cols();
        let pairs: Vec<String> = (2..10).flat_map(|n| [format!("x{n}"), format!("{n}x")]).collect();
        let pairs: Vec<&str> = pairs.iter().map(String::as_str).collect();
        // (what it reads as, how tall, from, to)
        let mut got: Vec<(Option<&str>, f64, usize, usize)> = Vec::new();
        for (p, q) in runs_of(&cols).into_iter().filter(|r| r.1 - r.0 >= 3) {
            let (l, r) = (x0 + p as i32, x0 + q as i32);
            let rows = Zone::new(size, (y0, top - 3), (l, r), on).rows();
            let a = rows.iter().position(|c| *c > 0)?;
            let b = rows.iter().rposition(|c| *c > 0)? + 1;
            let spot = (y0 + a as i32, y0 + b as i32, l, r);
            if q - p >= 11
                && let Some(w) = self.word(ink, spot, &pairs, 0.6, true)
            {
                return w.trim_matches('x').parse().ok(); // letters that touch
            }
            let w = self.word(
                ink,
                spot,
                &["2", "3", "4", "5", "6", "7", "8", "9", "x"],
                0.72,
                true,
            );
            got.push((w, (b - a) as f64, p, q));
        }
        for two in got.windows(2) {
            let (a, b) = (two[0], two[1]);
            if b.2 - a.3 > 5 {
                continue;
            }
            for (n, o) in [(a, b), (b, a)] {
                // beside the number stands an x, or at least a lower letter
                let low = o.0.is_none() && 0.5 * n.1 < o.1 && o.1 < 0.85 * n.1;
                if let Some(d) = n.0.filter(|d| *d != "x")
                    && (o.0 == Some("x") || low)
                {
                    return d.parse().ok();
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawings_are_all_there() {
        let g = glyphs();
        assert_eq!(g.frets[0].names.len(), 11);
        assert_eq!(
            (g.frets[1].names.len(), g.frets[1].names[19].as_str()),
            (20, "29")
        );
        assert_eq!((g.rests.len(), g.digits.len()), (4, 20));
        assert!(BENDS.iter().all(|b| g.words.iter().any(|w| w.name == b.0)));
    }
}
