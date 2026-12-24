#!/usr/bin/python3
"""Draws small tabs with known contents and checks that tab2gp reads them back. No song is used.

  python3 test_marks.py            run every case in several looks
  python3 test_marks.py --save D   also write the pictures to folder D
"""
import math, os, sys, tempfile, unittest, zipfile
from fractions import Fraction as F
from pathlib import Path
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import numpy as np
from PIL import Image, ImageDraw, ImageFont
import feedpak, marks, shapes, tab2gp as T

Z, SP, TOP = 4, 14.4, 60
SAVE = sys.argv.pop(sys.argv.index('--save') + 1) if '--save' in sys.argv else None
if SAVE: sys.argv.remove('--save')
SERIF = '/usr/share/fonts/urw-base35/C059-Bold.otf'; SANS = '/usr/share/fonts/urw-base35/NimbusSans-Regular.otf'
ROBOTO = str(T.HERE / 'Roboto-Bold.ttf')
# (sideways shift, letters on slurs, tuplet bracket, tuplet number over the staff, curved bend arrows, lettering, thickness of slurs)
LOOKS = [(0, False, False, False, 1, ROBOTO, 1.2), (.3, True, True, False, .7, SERIF, 1.5), (.5, True, False, True, .4, SANS, 1.2), (.75, False, True, False, 1, SERIF, 1.0)]


class Draw:
    def __init__(self, look, n=6, width=1100):
        self.dx, self.letters, self.bracket, self.above, self.curve, self.font, self.thick = look; self.n = n
        self.im = Image.new('L', (width * Z, 230 * Z), 255); self.d = ImageDraw.Draw(self.im); self.w = width; self.bot = TOP + (n - 1) * SP
        for i in range(n): self.line([(0, self.y(i)), (width, self.y(i))], .9, 130)
        self.bar(0)
    def y(self, s): return TOP + s * SP
    def line(self, pts, w=1.2, c=0): self.d.line([((x + self.dx) * Z, y * Z) for x, y in pts], fill=c, width=max(1, round(w * Z)), joint='curve')
    def poly(self, pts): self.d.polygon([((x + self.dx) * Z, y * Z) for x, y in pts], fill=0)
    def dot(self, x, y, r=2.3): self.d.ellipse([(x + self.dx - r) * Z, (y - r) * Z, (x + self.dx + r) * Z, (y + r) * Z], fill=0)
    def text(self, x, y, s, size=12, font=None): self.d.text(((x + self.dx) * Z, y * Z), s, font=ImageFont.truetype(font or self.font, round(size * Z)), fill=0, anchor='mm')
    def bar(self, x): self.line([(x + 1, TOP), (x + 1, self.bot)], 1.5)
    def repeat(self, x, end, count=None):
        k = -1 if end else 1
        self.d.rectangle([(x - 2 + self.dx) * Z, TOP * Z, (x + 2 + self.dx) * Z, self.bot * Z], fill=0); self.line([(x + 6 * k, TOP), (x + 6 * k, self.bot)], 1.3)
        mid = (TOP + self.bot) / 2
        for s in (-1, 1): self.dot(x + 12 * k, mid + s * SP)
        if count: self.text(x - 8, TOP - 14, f'x{count}', 13)
    def note(self, x, s, fret, ghost=False):
        t = 'X' if fret is None else str(fret); half = 9 if len(t) == 2 else 6
        self.d.rectangle([(x + self.dx - half) * Z, (self.y(s) - 6) * Z, (x + self.dx + half) * Z, (self.y(s) + 6) * Z], fill=255); self.text(x, self.y(s), t, 14.5, ROBOTO)
    def stem(self, x, d):
        b = self.bot
        if d >= 4: return
        self.line([(x, b + (22 if d >= 2 else 8)), (x, b + 37)], 1)
    def beam(self, x0, x1, level=0): self.d.rectangle([(x0 + self.dx - .5) * Z, (self.bot + 34.5 - 5 * level) * Z, (x1 + self.dx + .5) * Z, (self.bot + 37.5 - 5 * level) * Z], fill=0)
    def slur(self, x0, x1, s, w0=8, w1=8):
        a, b = x0 + w0, x1 - w1; h = min(9, 3 + (b - a) * .12); side = -1 if s < 4 else 1; y = self.y(s) + side * 4
        self.line([(a + (b - a) * i / 24, y + side * h * 4 * (i / 24) * (1 - i / 24)) for i in range(25)], self.thick)
        if self.letters: return (a + b) / 2, y + side * (h + 7)
    def slide(self, x0, x1, s, up, w=9): k = 4.5 if up else -4.5; self.line([(x0 + w, self.y(s) + k), (x1 - w, self.y(s) - k)], 1.2)
    def head(self, x, y, up=True): k = 1 if up else -1; self.poly([(x, y), (x - 3.3, y + 7 * k), (x + 3.3, y + 7 * k)])
    def bend(self, x, s, text, pre=False, release=False):
        tip = TOP - 26; ax = x if pre else x + 20
        if pre: self.line([(x, self.y(s) - 8), (x, tip + 5)])
        else:
            xs, ys = marks.bow(x + 8, self.y(s) - 1, ax, tip + 6, self.curve); self.line(list(zip(xs, ys)))
        self.head(ax, tip); self.text(ax, tip - 8, text, 11)
        if release:
            xs, ys = marks.bow(ax + 2, tip + 2, ax + 20, self.y(s) - 12, self.curve); self.line(list(zip(xs, ys))); self.head(ax + 20, self.y(s) - 6, False)
    def tuplet(self, x0, x1, n):
        y = TOP - 24 if self.above else self.bot + 48; m = (x0 + x1) / 2
        if self.bracket:
            for a, b in ((x0, m - 8), (m + 8, x1)): self.line([(a, y), (b, y)], 1)
            for a in (x0, x1): self.line([(a, y), (a, y - 5)], 1)
        self.text(m, y, str(n), 12)
    def ending(self, x0, x1, text): self.line([(x0 + 1, TOP - 18), (x0 + 1, TOP - 34), (x1 - 6, TOP - 34)], 1.1); self.text(x0 + 13, TOP - 25, text, 12)
    def read(self, name=''):
        im = self.im.resize((self.w, 230), Image.LANCZOS)
        if SAVE: Path(SAVE).mkdir(exist_ok=True); im.save(Path(SAVE) / f'{name}.png')
        bars = []
        for img, y0, k in T.staves(im): bars += T.read_staff(img, y0, k, READER, None)[0]
        T.link_ties(bars); T.fix_endings(bars); warn = []
        for b in bars:
            if b['beats']: marks.apply_tuplets(b, F(4))
            b['time'] = (4, 4); warn += b['warn'] + [w for c in b['beats'] for w in c['warn'] if 'unsure' not in w] + (['unread mark'] if b['extra'] > 12 else [])
        return bars, warn


READER = T.Reader()


def eighths(d, x0, frets, step=40, dur=F(1, 2)):
    """Beamed in fours (or whatever is given), all on the strings asked for: [(string, fret)]."""
    xs = [x0 + step * i for i in range(len(frets))]
    for x, f in zip(xs, frets):
        for s, v in f if isinstance(f, list) else [f]: d.note(x, s, v)
        d.stem(x, dur)
    d.beam(xs[0], xs[-1])
    if dur == F(1, 4): d.beam(xs[0], xs[-1], 1)
    return xs


def fx(b): return [[{k: v for k, v in t[5].items() if k != 'slur'} for t in c['notes']] for c in b['beats']]
def frets(b): return [[(t[1], t[2]) for t in sorted(c['notes'], key=lambda t: t[1])] for c in b['beats']]


class Marks(unittest.TestCase):
    def looks(self, f):
        for i, l in enumerate(LOOKS):
            with self.subTest(look=i): f(l, f'{self.id().split(".")[-1]}-{i}')

    def test_plain(self):
        def go(l, n):
            d = Draw(l); eighths(d, 40, [(0, 5), (1, 7), (2, 9), (3, 12), (4, 10), (5, 3), (5, 0), (4, 2)]); d.bar(400)
            (b, *_), w = d.read(n); self.assertEqual(w, []); self.assertEqual([x for q in fx(b) for x in q], [{}] * 8)
        self.looks(go)

    def test_hammer_and_pull(self):
        def go(l, n):
            for s in range(6):
                d = Draw(l); f = [5, 7, 5, 8, 8, 10, 12, 10]; xs = eighths(d, 40, [(s, v) for v in f])
                for i, up in ((0, 1), (2, 1), (4, 1), (6, 0)):
                    at = d.slur(xs[i], xs[i + 1], s, 10 if f[i] > 9 else 8, 10 if f[i + 1] > 9 else 8)
                    if at: d.text(*at, 'H' if up else 'P', 9)
                d.bar(400); (b, *_), w = d.read(f'{n}-{s}')
                self.assertEqual([q[0][1] for q in frets(b)], f); self.assertEqual([q[0].get('hopo') for q in fx(b)], ['ho', None, 'ho', None, 'ho', None, 'po', None], (s, n)); self.assertEqual(w, [], (s, n))
        self.looks(go)

    def test_long_slur(self):
        def go(l, n):
            d = Draw(l); xs = eighths(d, 40, [(2, 5), (2, 7), (2, 5), (3, 7), (3, 7), (3, 7), (3, 7), (3, 7)]); d.slur(xs[0], xs[2], 2); d.bar(400)
            (b, *_), w = d.read(n); self.assertEqual([q[0].get('hopo') for q in fx(b)][:4], ['ho', 'po', None, None])
        self.looks(go)

    def test_slides(self):
        def go(l, n):
            for s in range(6):
                d = Draw(l); f = [5, 7, 9, 7, 5, 12, 3, 3]; xs = eighths(d, 40, [(s, v) for v in f])
                d.slide(xs[0], xs[1], s, True); d.slide(xs[2], xs[3], s, False); d.slur(xs[2], xs[3], s); d.slide(xs[4], xs[5], s, True, 12); d.bar(400)
                (b, *_), w = d.read(f'{n}-{s}'); self.assertEqual([q[0].get('slide') for q in fx(b)], ['shift', None, 'legato', None, 'shift', None, None, None], (s, n)); self.assertEqual([q[0][1] for q in frets(b)], f)
                self.assertFalse(any('hopo' in q[0] for q in fx(b))); self.assertEqual(w, [], (s, n))
        self.looks(go)

    def test_slides_in_and_out(self):
        def go(l, n):
            d = Draw(l); xs = [60, 160, 260, 360]
            for x in xs: d.note(x, 2, 7); d.stem(x, 1)
            y = d.y(2); d.line([(69, y - 4), (81, y + 4)]); d.line([(169, y + 4), (181, y - 4)]); d.line([(239, y + 4), (251, y - 4)]); d.line([(339, y - 4), (351, y + 4)]); d.bar(440)
            (b, *_), w = d.read(n); self.assertEqual([q[0] for q in fx(b)], [{'out': 'down'}, {'out': 'up'}, {'in': 'below'}, {'in': 'above'}]); self.assertEqual(w, [])
        self.looks(go)

    def test_bends(self):
        def go(l, n):
            for s in range(4):
                for text, want in (('full', 2), ('1/2', 1), ('1/4', .5), ('1 1/2', 3)):
                    d = Draw(l)
                    for x in (60, 160, 260, 360): d.note(x, s, 7); d.stem(x, 1)
                    d.bend(60, s, text); d.bend(160, s, text, release=True); d.bend(260, s, text, pre=True); d.bar(440)
                    (b, *_), w = d.read(f'{n}-{s}-{want}'); got = [q[0].get('bend') for q in fx(b)]; m = (s, text, n)
                    self.assertEqual(got, [{'to': want, 'pre': False}, {'to': want, 'pre': False, 'release': True}, {'to': want, 'pre': True}, None], m); self.assertEqual(w, [], m)
        self.looks(go)

    def test_tuplets(self):
        def go(l, n):
            d = Draw(l); a = eighths(d, 40, [(2, 5), (2, 6), (2, 7)], 30); b_ = eighths(d, 140, [(3, 5), (3, 6), (3, 7)], 30); c = eighths(d, 240, [(1, 5), (1, 6)], 40)
            d.note(330, 0, 3); d.stem(330, 1); d.tuplet(a[0], a[-1], 3); d.tuplet(b_[0], b_[-1], 3); d.bar(400)
            (b, *_), w = d.read(n); self.assertEqual([c['dur'] for c in b['beats']], [F(1, 3)] * 6 + [F(1, 2)] * 2 + [F(1)]); self.assertEqual(w, [])
            d = Draw(l); q = [40, 100, 160]
            for x in q: d.note(x, 2, 5); d.stem(x, 1)
            d.tuplet(40, 160, 3); six = eighths(d, 220, [(1, v) for v in (5, 6, 7, 8, 7, 6)], 26, F(1, 4)); d.tuplet(six[0], six[-1], 6); d.note(400, 1, 5); d.stem(400, 1); d.bar(450)
            (b, *_), w = d.read(n + 'b'); self.assertEqual([c['dur'] for c in b['beats']], [F(2, 3)] * 3 + [F(1, 6)] * 6 + [F(1)]); self.assertEqual(w, [])
        self.looks(go)

    def test_repeats(self):
        def go(l, n):
            for count in (None, 3, 4):
                d = Draw(l)
                for k in range(4):
                    for i in range(4): d.note(40 + 200 * k + 40 * i, 2, k + 1); d.stem(40 + 200 * k + 40 * i, 1)
                d.bar(200); d.repeat(400, False); d.repeat(600, True, count); d.bar(800)
                b, w = d.read(f'{n}-{count}'); b = b[:4]; self.assertEqual([x['beats'][0]['notes'][0][2] for x in b], [1, 2, 3, 4]); self.assertEqual([(bool(x.get('start')), x.get('end')) for x in b], [(False, None), (False, None), (True, count or 2), (False, None)]); self.assertEqual(w, [])
                self.assertEqual(marks.play_order(b), [0, 1] + [2] * (count or 2) + [3])
        self.looks(go)

    def test_endings(self):
        def go(l, n):
            d = Draw(l)
            for k in range(4):
                for i in range(4): d.note(40 + 200 * k + 40 * i, 2, k + 1); d.stem(40 + 200 * k + 40 * i, 1)
            d.repeat(3, False); d.bar(200); d.bar(400); d.repeat(600, True); d.bar(800); d.ending(400, 600, '1.'); d.ending(600, 800, '2.')
            b, w = d.read(n); b = b[:4]; self.assertEqual([x.get('alt') for x in b], [None, None, {1}, {2}]); self.assertEqual(marks.play_order(b), [0, 1, 2, 0, 1, 3]); self.assertEqual(w, [])
        self.looks(go)

    def test_play_order(self):
        A, E = (lambda *n: {'alt': set(n)}), (lambda n=2: {'end': n}); go = lambda *b: marks.play_order(list(b))
        self.assertEqual(go({}, {}, {}), [0, 1, 2]); self.assertEqual(go({}, E(), {}), [0, 1, 0, 1, 2]); self.assertEqual(go({'start': 1, 'end': 3}, {'start': 1, 'end': 2}), [0, 0, 0, 1, 1])
        self.assertEqual(go({'start': 1}, {**A(1), **E()}, {**A(2), **E()}, A(3), {}), [0, 1, 0, 2, 0, 3, 4])
        self.assertEqual(go({'start': 1}, {**A(1, 2), **E(3)}, A(3), {'start': 1}, E()), [0, 1, 0, 1, 0, 2, 3, 4, 3, 4])

    def test_chord_shapes(self):
        X = -1; tun = T.TUNINGS[6]
        for want, fr, fi in (('C', [X, 3, 2, 0, 1, 0], [X, 3, 2, X, 1, X]), ('D', [X, X, 0, 2, 3, 2], [X, X, X, 1, 3, 2]), ('F', [1, 3, 3, 2, 1, 1], [1, 3, 4, 2, 1, 1]), ('Bm', [X, 2, 4, 4, 3, 2], [X, 1, 3, 4, 2, 1]),
                             ('A5', [5, 7, 7, X, X, X], [1, 3, 4, X, X, X]), ('D/F#', [2, 5, X, X, X, X], [1, 4, X, X, X, X]), ('Am', [X, 0, 2, 2, 1, 0], [X, X, 2, 3, 1, X])):
            self.assertEqual(shapes.name(fr, tun), want); self.assertEqual(shapes.name(fr, [t - 1 for t in tun]), want); self.assertEqual(shapes.fingers(fr), fi, want)
        import itertools
        for fr in itertools.product((-1, 0, 5, 6, 7, 8), repeat=6):
            fi = shapes.fingers(list(fr)); on = [(g, f) for f, g in zip(fr, fi) if f > 0]
            self.assertTrue(all(1 <= g <= 4 for g, _ in on), fr); self.assertTrue(all(g == X for f, g in zip(fr, fi) if f <= 0))
            for (g, f), (h, e) in itertools.combinations(on, 2): self.assertFalse(g == h and f != e, (fr, fi)); self.assertFalse(g < h and f > e, (fr, fi))
        beat = lambda *n: {'notes': [[0, s, f, 1, 1, {}] for s, f in n], 'dur': F(1), 'tie': False}
        b = [{'time': (4, 4), 'beats': [beat((4, 6), (3, 8), (2, 8), (1, 6)), beat((2, 8), (1, 6), (0, 6)), beat((4, None)), beat((4, 3), (3, 5), (2, 5), (1, 3))]}, {'time': (4, 4), 'beats': [beat((2, 5)), beat((2, 7)), beat((2, 5)), beat((1, 5))]}]
        shapes.label(b, tun); got = [(c.get('shape') or {}).get('name') for x in b for c in x['beats']]; self.assertEqual(got, ['Ebsus2'] * 3 + ['Csus2'] * 2 + [None] * 3)
        self.assertEqual(b[0]['beats'][1]['shape']['frets'], [X, 6, 8, 8, 6, 6]); self.assertEqual([c['shape']['first'] for c in b[0]['beats']], [True, False, False, True])
        c, _ = feedpak.chart(b, tun, [i * .5 for i in range(12)], 0, 'g'); self.assertEqual([(c['templates'][h['chord_id']]['name'], h['start_time'], h['end_time']) for h in c['handshapes']], [('Ebsus2', 0, 1.5), ('Csus2', 1.5, 2.5)])

    def test_files(self):
        """What was read arrives in both files."""
        d = Draw(LOOKS[0]); a = eighths(d, 40, [(2, 5), (2, 7), (2, 5)], 30); d.tuplet(a[0], a[-1], 3); d.slur(a[0], a[1], 2)
        for x in (150, 210, 270): d.note(x, 2, 7 if x != 210 else 9); d.stem(x, 1)
        d.slide(150, 210, 2, True); d.bend(270, 2, 'full'); d.repeat(400, True)
        b, _ = d.read('files'); b = b[:1]; tun = T.TUNINGS[6]
        with tempfile.TemporaryDirectory() as t:
            p = Path(t) / 'x.gp'; T.write_gp(p, b, tun, 120, 't', 'a', {}, 'g')
            import xml.etree.ElementTree as ET
            x = ET.fromstring(zipfile.ZipFile(p).read('Content/score.gpif')); props = [q.get('name') for q in x.iter('Property')]
        for k in ('HopoOrigin', 'HopoDestination', 'Slide', 'Bended', 'BendDestinationValue'): self.assertIn(k, props)
        self.assertEqual([(q.get('num'), q.get('den')) for q in x.iter('PrimaryTuplet')], [('3', '2')]); self.assertEqual([q.get('count') for q in x.iter('Repeat')], ['2'])
        c, _ = feedpak.chart(marks.unroll(b), tun, [i * .5 for i in range(12)], 0, 'g'); ns = c['notes']
        self.assertEqual(len(ns), 12); self.assertTrue(ns[1]['ho']); self.assertAlmostEqual(ns[1]['t'], .167, 3); self.assertEqual(ns[3]['sl'], 9); self.assertEqual(ns[5]['bn'], 2); self.assertEqual(ns[6]['t'], 2.0)


if __name__ == '__main__': unittest.main()
