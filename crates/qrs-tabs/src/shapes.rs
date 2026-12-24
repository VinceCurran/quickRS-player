//! Chord shapes: which frets the hand holds, for how long, what the chord is called and which finger goes where.

use std::collections::{BTreeMap, BTreeSet};

use crate::bars::{Bar, Beat, Shape};

const NOTES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

/// Standard tuning, low string first.
pub fn standard(strings: usize) -> &'static [i32] {
    match strings {
        4 => &[28, 33, 38, 43],
        5 => &[23, 28, 33, 38, 43],
        7 => &[35, 40, 45, 50, 55, 59, 64],
        _ => &[40, 45, 50, 55, 59, 64],
    }
}

/// Half steps over the root, and what that's called; the first that fits wins.
const KINDS: [(&[i32], &str); 29] = [
    (&[0, 7], "5"),
    (&[0, 4, 7], ""),
    (&[0, 3, 7], "m"),
    (&[0, 4, 7, 10], "7"),
    (&[0, 3, 7, 10], "m7"),
    (&[0, 4, 7, 11], "maj7"),
    (&[0, 5, 7], "sus4"),
    (&[0, 2, 7], "sus2"),
    (&[0, 5, 7, 10], "7sus4"),
    (&[0, 2, 7, 10], "7sus2"),
    (&[0, 4, 7, 9], "6"),
    (&[0, 3, 7, 9], "m6"),
    (&[0, 2, 4, 7], "add9"),
    (&[0, 2, 3, 7], "m(add9)"),
    (&[0, 2, 4, 7, 10], "9"),
    (&[0, 2, 3, 7, 10], "m9"),
    (&[0, 2, 4, 7, 11], "maj9"),
    (&[0, 4, 10], "7"),
    (&[0, 3, 10], "m7"),
    (&[0, 4, 11], "maj7"),
    (&[0, 3, 6], "dim"),
    (&[0, 3, 6, 10], "m7b5"),
    (&[0, 3, 6, 9], "dim7"),
    (&[0, 4, 8], "aug"),
    (&[0, 3, 5, 7, 10], "m11"),
    (&[0, 4, 7, 9, 10], "13"),
    (&[0, 3, 4, 7, 10], "7#9"),
    (&[0, 4], ""),
    (&[0, 3], "m"),
];

fn kind(pcs: &BTreeSet<i32>, root: i32, of: &[(&[i32], &'static str)]) -> Option<&'static str> {
    let iv: BTreeSet<i32> = pcs.iter().map(|p| (p - root).rem_euclid(12)).collect();
    of.iter()
        .find(|k| iv.len() == k.0.len() && k.0.iter().all(|i| iv.contains(i)))
        .map(|k| k.1)
}

/// The chord's name by its shape: a guitar tuned down as a whole keeps the usual names. Empty if it has none.
pub fn name(frets: &[i32], tuning: &[i32]) -> String {
    let std = standard(tuning.len());
    let down: BTreeSet<i32> = tuning.iter().zip(std).map(|(a, b)| a - b).collect();
    let base = if std.len() == tuning.len() && down.len() == 1 {
        std
    } else {
        tuning
    };
    let mid: BTreeSet<i32> = base
        .iter()
        .zip(frets)
        .filter(|(_, f)| **f >= 0)
        .map(|(o, f)| o + f)
        .collect();
    let pcs: BTreeSet<i32> = mid.iter().map(|m| m % 12).collect();
    let Some(bass) = mid.first().map(|m| m % 12).filter(|_| pcs.len() > 1) else {
        return String::new();
    };
    let named = |root: i32, k: &str| {
        let over = if root == bass {
            String::new()
        } else {
            format!("/{}", NOTES[bass as usize])
        };
        format!("{}{k}{over}", NOTES[root as usize])
    };
    let roots = std::iter::once(bass).chain(pcs.iter().copied().filter(|p| *p != bass));
    for root in roots {
        if let Some(k) = kind(&pcs, root, &KINDS) {
            return named(root, k);
        }
    }
    // a bass note under a plain chord
    let up: BTreeSet<i32> = pcs.iter().copied().filter(|p| *p != bass).collect();
    up.iter()
        .find_map(|root| Some(named(*root, kind(&up, *root, &KINDS[1..7])?)))
        .unwrap_or_default()
}

/// 1 index to 4 little finger for each string, low string first; -1 where none is needed. A usual way to hold it, not
/// the only one.
pub fn fingers(frets: &[i32]) -> Vec<i32> {
    let mut out = vec![-1; frets.len()];
    let down: Vec<usize> = (0..frets.len()).filter(|s| frets[*s] > 0).collect();
    let Some(lo) = down.iter().map(|s| frets[*s]).min() else {
        return out;
    };
    let first: Vec<usize> = down.iter().copied().filter(|s| frets[*s] == lo).collect();
    let (a, b) = (first[0], first[first.len() - 1]);
    let inside = &frets[a..=b];
    let across = first.len() > 1 && !inside.contains(&0);
    let barre = across
        && (down.len() > 4
            || (b - a > 2 && inside.iter().any(|f| *f > lo))
            || (first.len() == down.len() && first.len() > 3));
    let mut k = 1;
    if barre {
        first.iter().for_each(|s| out[*s] = 1);
        k = 2;
    }
    let mut rest: Vec<(i32, usize)> = down
        .iter()
        .filter(|s| out[**s] < 0)
        .map(|s| (frets[*s], *s))
        .collect();
    rest.sort_unstable();
    if rest.len() as i32 > 5 - k {
        // more strings than fingers: one finger lies over each fret
        let up: BTreeSet<i32> = rest.iter().map(|r| r.0).collect();
        for (f, s) in rest {
            out[s] = (k + up.iter().position(|u| *u == f).unwrap_or(0) as i32).min(4);
        }
        return out;
    }
    for (i, (f, s)) in rest.iter().enumerate() {
        // one finger per fret, with enough left for the others
        let left = (rest.len() - i - 1) as i32;
        out[*s] = k.max((f - lo + 1).min(4)).min(4 - left);
        k = out[*s] + 1;
    }
    out
}

/// Runs of beats the hand can hold as one shape: first beat, one past the last, and the frets, low string first. A run
/// ends where a string needs another fret, or the reach would go past four frets.
fn held(beats: &[&mut Beat], strings: usize) -> Vec<(usize, usize, Vec<i32>)> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut shape: BTreeMap<usize, i32> = BTreeMap::new();
    let mut thick = false;
    let frets = |s: &BTreeMap<usize, i32>| (0..strings).map(|k| s.get(&k).copied().unwrap_or(-1)).collect();
    for (i, c) in beats.iter().enumerate() {
        let new: BTreeMap<usize, i32> = c
            .notes
            .iter()
            .filter_map(|n| Some((strings - 1 - n.line, n.fret?)))
            .collect();
        if new.is_empty() {
            continue;
        }
        let mut both = shape.clone();
        both.extend(&new);
        let down = || both.values().filter(|f| **f > 0);
        let reach = down().max().unwrap_or(&0) - down().min().unwrap_or(&0);
        let moves = new.iter().any(|(s, f)| shape.get(s).is_some_and(|g| g != f))
            || reach > 3
            || (!shape.is_empty() && !thick && new.len() < 2 && shape.len() < 2)
            || (thick && new.len() == 1 && !new.keys().all(|s| shape.contains_key(s)));
        if moves {
            if thick && shape.len() > 1 {
                out.push((from, i, frets(&shape)));
            }
            thick = new.len() > 1;
            (from, shape) = (i, new);
        } else {
            if shape.is_empty() {
                from = i;
            }
            thick |= new.len() > 1;
            shape = both;
        }
    }
    if thick && shape.len() > 1 {
        out.push((from, beats.len(), frets(&shape)));
    }
    out
}

/// Mark every beat of a shape with it; `first` where the hand moves to it.
pub fn label(bars: &mut [Bar], tuning: &[i32]) {
    let mut beats: Vec<&mut Beat> = bars.iter_mut().flat_map(|b| &mut b.beats).collect();
    let mut last: Option<Vec<i32>> = None;
    for (a, b, frets) in held(&beats, tuning.len()) {
        let shape = Shape {
            name: name(&frets, tuning),
            fingers: fingers(&frets),
            frets: frets.clone(),
            ..Default::default()
        };
        for (i, c) in beats[a..b].iter_mut().enumerate() {
            c.shape = Some(Shape {
                first: i == 0 && last.as_ref() != Some(&frets),
                start: i == 0,
                ..shape.clone()
            });
        }
        last = Some(frets);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bars::{Note, Signs, whole};

    const X: i32 = -1;

    #[test]
    fn chords_get_their_usual_names_and_fingers() {
        let tun = standard(6).to_vec();
        let down: Vec<i32> = tun.iter().map(|t| t - 1).collect();
        for (want, fr, fi) in [
            ("C", [X, 3, 2, 0, 1, 0], [X, 3, 2, X, 1, X]),
            ("D", [X, X, 0, 2, 3, 2], [X, X, X, 1, 3, 2]),
            ("F", [1, 3, 3, 2, 1, 1], [1, 3, 4, 2, 1, 1]),
            ("Bm", [X, 2, 4, 4, 3, 2], [X, 1, 3, 4, 2, 1]),
            ("A5", [5, 7, 7, X, X, X], [1, 3, 4, X, X, X]),
            ("D/F#", [2, 5, X, X, X, X], [1, 4, X, X, X, X]),
            ("Am", [X, 0, 2, 2, 1, 0], [X, X, 2, 3, 1, X]),
        ] {
            assert_eq!(name(&fr, &tun), want);
            assert_eq!(name(&fr, &down), want);
            assert_eq!(fingers(&fr), fi, "{want}");
        }
    }

    #[test]
    fn every_fingering_can_be_held() {
        let some = [-1, 0, 5, 6, 7, 8];
        for n in 0..some.len().pow(6) {
            let fr: Vec<i32> = (0..6).map(|i| some[n / some.len().pow(i) % some.len()]).collect();
            let fi = fingers(&fr);
            let on: Vec<(i32, i32)> = fi
                .iter()
                .zip(&fr)
                .filter(|(_, f)| **f > 0)
                .map(|(g, f)| (*g, *f))
                .collect();
            assert!(on.iter().all(|(g, _)| (1..=4).contains(g)), "{fr:?}");
            assert!(fi.iter().zip(&fr).all(|(g, f)| *f > 0 || *g == X));
            for (i, (g, f)) in on.iter().enumerate() {
                for (h, e) in &on[i + 1..] {
                    assert!(
                        !(g == h && f != e) && !(g < h && f > e) && !(h < g && e > f),
                        "{fr:?} {fi:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_held_chord_is_one_shape() {
        let beat = |notes: &[(usize, i32)]| Beat {
            dur: whole(1),
            notes: notes
                .iter()
                .map(|(line, f)| Note {
                    line: *line,
                    fret: (*f >= 0).then_some(*f),
                    lead: 1.0,
                    signs: Signs::default(),
                })
                .collect(),
            ..Beat::at(0.0)
        };
        let bar = |beats| Bar {
            beats,
            time: (4, 4),
            ..Default::default()
        };
        let mut b = [
            bar(vec![
                beat(&[(4, 6), (3, 8), (2, 8), (1, 6)]),
                beat(&[(2, 8), (1, 6), (0, 6)]),
                beat(&[(4, X)]),
                beat(&[(4, 3), (3, 5), (2, 5), (1, 3)]),
            ]),
            bar(vec![
                beat(&[(2, 5)]),
                beat(&[(2, 7)]),
                beat(&[(2, 5)]),
                beat(&[(1, 5)]),
            ]),
        ];
        label(&mut b, standard(6));
        let got: Vec<&str> = b
            .iter()
            .flat_map(|b| &b.beats)
            .map(|c| c.shape.as_ref().map_or("", |s| s.name.as_str()))
            .collect();
        assert_eq!(got, ["Ebsus2", "Ebsus2", "Ebsus2", "Csus2", "Csus2", "", "", ""]);
        let first: Vec<bool> = b[0]
            .beats
            .iter()
            .filter_map(|c| Some(c.shape.as_ref()?.first))
            .collect();
        assert_eq!(first, [true, false, false, true]);
        assert_eq!(b[0].beats[1].shape.as_ref().unwrap().frets, [X, 6, 8, 8, 6, 6]);
    }
}
