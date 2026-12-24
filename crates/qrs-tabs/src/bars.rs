//! What was read: bars of beats, each beat with its notes, their signs and how long it lasts.

use std::collections::BTreeSet;
use std::ops::{Add, Div, Mul, Sub};

/// An exact fraction (lengths are counted in quarter notes, and triplets don't fit a float).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Frac {
    pub n: i64,
    pub d: i64,
}

pub const fn whole(n: i64) -> Frac {
    Frac { n, d: 1 }
}

pub fn frac(n: i64, d: i64) -> Frac {
    let (mut a, mut b) = (n.abs(), d.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let g = a.max(1) * d.signum();
    Frac { n: n / g, d: d / g }
}

impl Frac {
    pub fn f(self) -> f64 {
        self.n as f64 / self.d as f64
    }
}

impl Add for Frac {
    type Output = Frac;
    fn add(self, o: Frac) -> Frac {
        frac(self.n * o.d + o.n * self.d, self.d * o.d)
    }
}

impl Sub for Frac {
    type Output = Frac;
    fn sub(self, o: Frac) -> Frac {
        frac(self.n * o.d - o.n * self.d, self.d * o.d)
    }
}

impl Mul for Frac {
    type Output = Frac;
    fn mul(self, o: Frac) -> Frac {
        frac(self.n * o.n, self.d * o.d)
    }
}

impl Div for Frac {
    type Output = Frac;
    fn div(self, o: Frac) -> Frac {
        frac(self.n * o.d, self.d * o.n)
    }
}

impl std::iter::Sum for Frac {
    fn sum<I: Iterator<Item = Frac>>(it: I) -> Frac {
        it.fold(whole(0), |a, b| a + b)
    }
}

impl PartialOrd for Frac {
    fn partial_cmp(&self, o: &Frac) -> Option<std::cmp::Ordering> {
        Some((self.n * o.d).cmp(&(o.n * self.d)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slide {
    /// To the next note, which is picked again.
    Shift,
    /// To the next note, on one pick.
    Legato,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hopo {
    Hammer,
    Pull,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    /// Half steps.
    pub to: f64,
    /// Bent before it's picked.
    pub pre: bool,
    pub release: bool,
}

/// The signs on a note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signs {
    pub slide: Option<Slide>,
    /// It starts a hammer-on or pull-off...
    pub hopo: Option<Hopo>,
    /// ...or is where one lands.
    pub from: Option<Hopo>,
    /// Under a slur with the next note.
    pub slur: bool,
    /// Slides off to nowhere: up (true) or down.
    pub out: Option<bool>,
    /// Slides in from nowhere: from below (true) or above.
    pub into: Option<bool>,
    pub bend: Option<Bend>,
}

#[derive(Clone, Debug)]
pub struct Note {
    /// 0 is the top line of the staff (the thinnest string).
    pub line: usize,
    /// None: muted, an X.
    pub fret: Option<i32>,
    /// How far ahead of the next best reading it was.
    pub lead: f32,
    pub signs: Signs,
}

/// The chord a beat belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub name: String,
    /// Low string first, -1: not played.
    pub frets: Vec<i32>,
    /// 1 index to 4 little finger, -1: none.
    pub fingers: Vec<i32>,
    /// The hand moves to it here.
    pub first: bool,
    /// A held run starts here (the hand may be there already).
    pub start: bool,
}

#[derive(Clone, Debug)]
pub struct Beat {
    pub x: f64,
    pub stem: bool,
    /// A half note's short stem.
    pub half: bool,
    pub notes: Vec<Note>,
    pub rest: bool,
    /// A whole-bar rest.
    pub whole: bool,
    pub ghost: bool,
    pub stacc: bool,
    pub tie: bool,
    /// Drawn in brackets (a tied note is too).
    pub bracket: bool,
    /// In quarter notes.
    pub dur: Frac,
    /// As drawn, when it's in a triplet or other group.
    pub drawn: Option<Frac>,
    pub group: Option<(i64, i64)>,
    /// The strings (staff lines) that ring on into the next beat.
    pub rings: BTreeSet<usize>,
    pub shape: Option<Shape>,
    pub warn: Vec<String>,
}

impl Beat {
    pub fn at(x: f64) -> Beat {
        Beat {
            x,
            stem: false,
            half: false,
            notes: Vec::new(),
            rest: false,
            whole: false,
            ghost: false,
            stacc: false,
            tie: false,
            bracket: false,
            dur: whole(4),
            drawn: None,
            group: None,
            rings: BTreeSet::new(),
            shape: None,
            warn: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Bar {
    /// No beats: this many bars of rest (0: it has beats).
    pub rest: usize,
    pub beats: Vec<Beat>,
    pub warn: Vec<String>,
    /// Something like a time signature stands before its first beat.
    pub sig: bool,
    /// Pixels of ink nothing accounts for.
    pub extra: usize,
    pub groups: Vec<(f64, i64)>,
    /// A repeat starts here.
    pub start: bool,
    /// A repeat ends here, played this many times.
    pub end: Option<u32>,
    /// The ending this bar is in (its numbers; empty: not readable).
    pub alt: Option<BTreeSet<u32>>,
    pub alt_new: bool,
    pub time: (i64, i64),
}

impl Bar {
    /// How long it should be, in quarter notes.
    pub fn length(&self) -> Frac {
        frac(self.time.0 * 4, self.time.1)
    }
}

/// Give tied beats their notes and mark which strings ring on into the next beat.
pub fn link_ties(bars: &mut [Bar]) {
    let mut prev: Option<(usize, usize)> = None;
    for b in 0..bars.len() {
        for c in 0..bars[b].beats.len() {
            if bars[b].beats[c].tie {
                let src = prev
                    .map(|(b, c)| bars[b].beats[c].notes.clone())
                    .unwrap_or_default();
                let beat = &mut bars[b].beats[c];
                if beat.notes.is_empty() {
                    beat.notes = src
                        .iter()
                        .map(|n| Note {
                            signs: Signs::default(),
                            ..n.clone()
                        })
                        .collect();
                }
                let same = !beat.notes.is_empty()
                    && beat
                        .notes
                        .iter()
                        .all(|n| src.iter().any(|s| s.line == n.line && s.fret == n.fret));
                if same {
                    let lines = beat.notes.iter().map(|n| n.line).collect();
                    if let Some((b, c)) = prev {
                        bars[b].beats[c].rings = lines;
                    }
                } else {
                    beat.tie = false;
                    beat.warn
                        .push("tie that does not match the chord before it".into());
                }
            }
            prev = Some((b, c));
        }
    }
}

/// An ending goes on over the next line, and one whose number is unreadable follows the one before.
pub fn fix_endings(bars: &mut [Bar]) {
    let mut last = 0;
    for i in 0..bars.len() {
        let Some(alt) = bars[i].alt.clone() else {
            last = 0;
            continue;
        };
        if alt.is_empty() {
            let new = bars[i].alt_new;
            bars[i].alt = Some(if new || last == 0 {
                BTreeSet::from([last + 1])
            } else {
                bars[i - 1].alt.clone().unwrap_or_default()
            });
            if new {
                bars[i].warn.push(format!(
                    "ending without a readable number, taken as ending {}",
                    last + 1
                ));
            }
        }
        last = bars[i].alt.as_ref().and_then(|a| a.last().copied()).unwrap_or(0);
    }
    if bars.iter().any(|b| b.end.is_some()) {
        return;
    }
    for b in bars.iter_mut().filter(|b| b.start) {
        b.warn
            .push("repeat that starts but never ends, played once".into());
    }
}

/// The bars in the order they're played, repeats and endings followed.
pub fn play_order(bars: &[Bar]) -> Vec<usize> {
    let ending = |i: usize| bars.get(i).and_then(|b| b.alt.as_ref()).filter(|a| !a.is_empty());
    let (mut out, mut i, mut start, mut turn) = (Vec::new(), 0, 0, 1);
    while i < bars.len() && out.len() < 5000 {
        let b = &bars[i];
        if b.start && i != start {
            (start, turn) = (i, 1);
        }
        if ending(i).is_some_and(|a| !a.contains(&turn)) {
            i += 1;
            continue;
        }
        out.push(i);
        if let Some(times) = b.end {
            let mut most = times;
            if let Some(a) = ending(i) {
                most = a.last().copied().unwrap_or(1);
                let mut j = i;
                while let Some(a) = ending(j) {
                    most = most.max(a.last().copied().unwrap_or(1));
                    j += 1;
                }
            }
            if turn < most {
                turn += 1;
                i = start;
                continue;
            }
            if ending(i + 1).is_none() {
                (start, turn) = (i + 1, 1);
            }
        } else if ending(i).is_some() && ending(i + 1).is_none() {
            (start, turn) = (i + 1, 1);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(start: bool, end: u32, alt: &[u32]) -> Bar {
        Bar {
            start,
            end: (end > 0).then_some(end),
            alt: (!alt.is_empty()).then(|| alt.iter().copied().collect()),
            ..Default::default()
        }
    }

    #[test]
    fn repeats_and_endings_are_followed() {
        let p = b(false, 0, &[]);
        assert_eq!(play_order(&[p.clone(), p.clone()]), [0, 1]);
        assert_eq!(
            play_order(&[p.clone(), b(false, 2, &[]), p.clone()]),
            [0, 1, 0, 1, 2]
        );
        assert_eq!(play_order(&[b(true, 3, &[]), b(true, 2, &[])]), [0, 0, 0, 1, 1]);
        assert_eq!(
            play_order(&[
                b(true, 0, &[]),
                b(false, 2, &[1]),
                b(false, 2, &[2]),
                b(false, 0, &[3]),
                p.clone()
            ]),
            [0, 1, 0, 2, 0, 3, 4]
        );
        assert_eq!(
            play_order(&[
                b(true, 0, &[]),
                b(false, 3, &[1, 2]),
                b(false, 0, &[3]),
                b(true, 0, &[]),
                b(false, 2, &[])
            ]),
            [0, 1, 0, 1, 0, 2, 3, 4, 3, 4]
        );
    }

    #[test]
    fn fractions_stay_exact() {
        assert_eq!(frac(1, 2) * frac(2, 3) + frac(1, 6), frac(1, 2));
        assert_eq!(whole(1) - frac(2, 4), frac(1, 2));
        assert_eq!(frac(3, -6), frac(-1, 2));
        assert!(frac(1, 3) < frac(1, 2) && frac(4, 2) == whole(2));
        assert_eq!([frac(1, 3); 3].into_iter().sum::<Frac>(), whole(1));
    }
}
