"""Chord shapes: which frets the hand holds, for how long, what the chord is called and which finger goes where."""

NOTES = ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B']
STD = {6: [40, 45, 50, 55, 59, 64], 4: [28, 33, 38, 43], 5: [23, 28, 33, 38, 43], 7: [35, 40, 45, 50, 55, 59, 64]}
# intervals over the root; the first that fits wins
KINDS = [({0, 7}, '5'), ({0, 4, 7}, ''), ({0, 3, 7}, 'm'), ({0, 4, 7, 10}, '7'), ({0, 3, 7, 10}, 'm7'), ({0, 4, 7, 11}, 'maj7'), ({0, 5, 7}, 'sus4'), ({0, 2, 7}, 'sus2'),
         ({0, 5, 7, 10}, '7sus4'), ({0, 2, 7, 10}, '7sus2'), ({0, 4, 7, 9}, '6'), ({0, 3, 7, 9}, 'm6'), ({0, 2, 4, 7}, 'add9'), ({0, 2, 3, 7}, 'm(add9)'), ({0, 2, 4, 7, 10}, '9'), ({0, 2, 3, 7, 10}, 'm9'),
         ({0, 2, 4, 7, 11}, 'maj9'), ({0, 4, 10}, '7'), ({0, 3, 10}, 'm7'), ({0, 4, 11}, 'maj7'), ({0, 3, 6}, 'dim'), ({0, 3, 6, 10}, 'm7b5'), ({0, 3, 6, 9}, 'dim7'), ({0, 4, 8}, 'aug'),
         ({0, 3, 7, 10, 5}, 'm11'), ({0, 4, 7, 10, 9}, '13'), ({0, 4, 7, 10, 3}, '7#9'), ({0, 4}, ''), ({0, 3}, 'm')]


def name(frets, tuning):
    """The chord's name by its shape: a guitar tuned down as a whole keeps the usual names. '' if it has none."""
    std = STD.get(len(tuning)); down = {a - b for a, b in zip(tuning, std)} if std else set()
    base = std if len(down) == 1 else tuning
    mid = sorted(o + f for o, f in zip(base, frets) if f >= 0); pcs = {m % 12 for m in mid}
    if len(pcs) < 2: return ''
    bass = mid[0] % 12
    for root in [bass] + sorted(pcs - {bass}):
        iv = {(p - root) % 12 for p in pcs}
        for want, kind in KINDS:
            if iv == want: return NOTES[root] + kind + ('' if root == bass else '/' + NOTES[bass])
    # a bass note under a plain chord
    up = {m % 12 for m in mid if m % 12 != bass}
    for root in sorted(up):
        iv = {(p - root) % 12 for p in up}
        for want, kind in KINDS[1:7]:
            if iv == want: return NOTES[root] + kind + '/' + NOTES[bass]
    return ''


def fingers(frets):
    """1 index to 4 little finger for each string, low string first; -1 where none is needed. A usual way to hold it, not the only one."""
    out = [-1] * len(frets); down = [(f, s) for s, f in enumerate(frets) if f > 0]
    if not down: return out
    lo = min(f for f, _ in down); first = [s for f, s in down if f == lo]
    inside = frets[first[0]:first[-1] + 1]
    barre = len(first) > 1 and 0 not in inside and (len(down) > 4 or (first[-1] - first[0] > 2 and any(f > lo for f in inside)))
    if len(first) == len(down) and len(first) > 3 and 0 not in inside: barre = True
    k = 1
    if barre:
        for s in first: out[s] = 1
        k = 2
    rest = sorted((f, s) for f, s in down if out[s] < 0)
    if len(rest) > 5 - k:                                                   # more strings than fingers: one finger lies over each fret
        up = sorted({f for f, _ in rest})
        for f, s in rest: out[s] = min(4, k + up.index(f))
        return out
    for i, (f, s) in enumerate(rest):
        left = len(rest) - i - 1
        n = out[s] = min(max(k, min(4, f - lo + 1)), 4 - left); k = n + 1       # one finger per fret, with enough left for the others
    return out


def held(beats, ns):
    """Runs of beats the hand can hold as one shape: [(first beat, one past the last, frets low string first)].
    A run ends where a string needs another fret, or the reach would go past four frets."""
    out, a, shape, thick = [], 0, {}, False
    def close(b):
        if thick and len(shape) > 1: out.append((a, b, [shape.get(s, -1) for s in range(ns)]))
    for i, c in enumerate(beats):
        new = {ns - 1 - n[1]: n[2] for n in c['notes'] if n[2] is not None}
        if not new: continue
        both = {**shape, **new}; f = [v for v in both.values() if v > 0]
        if any(shape.get(s, v) != v for s, v in new.items()) or (f and max(f) - min(f) > 3) or (shape and not thick and len(new) < 2 and len(shape) < 2) or (thick and len(new) == 1 and not set(new) <= set(shape)):
            close(i); a, shape, thick = i, new, len(new) > 1
        else:
            if not shape: a = i
            shape = both; thick = thick or len(new) > 1
    close(len(beats)); return out


def label(bars, tuning):
    """Mark every beat of a shape with c['shape'] = {name, frets, fingers, first}; first is true where the hand moves to it."""
    beats = [c for b in bars for c in b['beats']]; ns = len(tuning); last = None
    for a, b, fr in held(beats, ns):
        d = {'name': name(fr, tuning), 'frets': fr, 'fingers': fingers(fr)}; new = True
        for c in beats[a:b]:
            c['shape'] = {**d, 'first': new and fr != last}
            if new: c['shape']['start'] = True
            new = False
        last = fr
