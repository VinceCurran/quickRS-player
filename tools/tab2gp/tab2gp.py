#!/usr/bin/python3
"""tab2gp - turn a printed guitar-tab PDF (or PNG/JPG) into a Guitar Pro .gp file,
with chord shapes over the tab,
and a quickRS .feedpak song.

Reads: frets, X (muted) notes, ghost notes in brackets, staccato dots, bar lines,
beamed and flagged rhythms, dotted notes, rests, ties, the tempo mark, hammer-ons, pull-offs, slides, bends,
triplets (and groups of 5, 6 and 7), repeats and first/second endings.
Does NOT read: vibrato, palm mutes, harmonics, jumps such as D.S. al Coda, lyrics, section names. Bars that hold something
unread, or whose rhythm does not add up, are listed at the end so you can fix them by hand.

quickRS songs, three ways:
  tab2gp tab.pdf                                       uses the song with the PDF's title in the quickRS folder,
                                                       or a synth guitar and a click if there is none
  tab2gp tab.pdf --song "existing song.psarc"          adds the tab as a new part, lined up automatically
  tab2gp tab.pdf --audio song.mp3 --start 4.2          bar 1 begins 4.2 s in, steady tempo
"""
import argparse, copy, json, os, re, shutil, subprocess, sys, tempfile, zipfile
from fractions import Fraction as F
from pathlib import Path
from xml.sax.saxutils import escape
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1"); os.environ.setdefault("OMP_NUM_THREADS", "1")   # tiny matrices: threads only slow it down
sys.dont_write_bytecode = True
try:
    import numpy as np
    from PIL import Image, ImageDraw, ImageFont
except ImportError as e: sys.exit(f'tab2gp needs the Python packages numpy, Pillow and PyYAML ({e.name} is missing). On Fedora: sudo dnf install python3-numpy python3-pillow python3-pyyaml')
import marks, shapes

HERE = Path(__file__).resolve().parent
BENDS = {'full': 2, '1/2': 1, '1/4': .5, '3/4': 1.5, '1 1/2': 3, '2': 4, '1½': 3, '½': 1, '¼': .5, '¾': 1.5}      # in half steps
SP = 14.4                      # string spacing every staff is scaled to, in pixels
LEFT = 20                      # blank margin added on the left of each staff
NAMES = {F(4): ('Whole', 0), F(3): ('Half', 1), F(2): ('Half', 0), F(3, 2): ('Quarter', 1), F(1): ('Quarter', 0),
         F(3, 4): ('Eighth', 1), F(1, 2): ('Eighth', 0), F(3, 8): ('16th', 1), F(1, 4): ('16th', 0),
         F(3, 16): ('32nd', 1), F(1, 8): ('32nd', 0)}
TUNINGS = {6: [40, 45, 50, 55, 59, 64], 4: [28, 33, 38, 43], 5: [23, 28, 33, 38, 43], 7: [35, 40, 45, 50, 55, 59, 64]}
PC = {'C': 0, 'D': 2, 'E': 4, 'F': 5, 'G': 7, 'A': 9, 'B': 11}


def runs(mask):
    """[start, end) of each run of True."""
    d = np.diff(np.concatenate([[0], np.asarray(mask).astype(int), [0]]))
    return list(zip(np.flatnonzero(d == 1), np.flatnonzero(d == -1)))


# ---------- pages -> staves ----------
def load_images(path, render):
    if path.suffix.lower() != '.pdf':
        return [Image.open(path).convert('L')]
    with tempfile.TemporaryDirectory() as t:
        if not render:
            subprocess.run(['pdfimages', '-png', str(path), t + '/i'], check=True, stderr=subprocess.DEVNULL)
            ims = [Image.open(p).convert('L') for p in sorted(Path(t).glob('*.png'))]
            if any(find_staves(np.asarray(i)) for i in ims):
                return ims
        subprocess.run(['pdftoppm', '-r', '200', '-png', str(path), t + '/p'], check=True)
        return [Image.open(p).convert('L') for p in sorted(Path(t).glob('p*.png'))]


def find_staves(a):
    """Groups of 4-7 evenly spaced long horizontal lines: [(y of each line)]."""
    dark = a < 215
    need = max(20, a.shape[1] * .02)
    # count only pixels in unbroken horizontal strokes, so rows of digits do not look like lines
    k = max(7, a.shape[1] // 160)
    cs = np.cumsum(np.pad(dark.astype(int), ((0, 0), (1, 0))), 1)
    strokes = (cs[:, k:] - cs[:, :-k] == k).sum(1)
    # next to a string line, short strokes are rests and tie curves
    near = np.array([strokes[max(0, y - 8):y + 9].max() for y in range(len(strokes))])
    ys = [(s + e - 1) / 2 for s, e in runs((strokes > need) & (strokes > .35 * near)) if e - s <= max(3, a.shape[1] / 500)]
    out, i = [], 0
    while i < len(ys) - 3:
        best = None
        for j in range(i + 1, min(i + 3, len(ys))):
            gap = ys[j] - ys[i]
            if gap < 6: continue
            g = [ys[i], ys[j]]
            for y in ys[j + 1:]:
                step = (g[-1] - g[0]) / (len(g) - 1)
                if abs(y - g[-1] - step) <= max(1.3, .09 * step): g.append(y)
                elif y > g[-1] + 1.3 * step: break
            if 4 <= len(g) <= 7 and (best is None or len(g) > len(best)): best = g
        if best:
            # real string lines all start and stop at the same place; lines of text do not
            ends = [np.flatnonzero(dark[max(0, int(y) - 1):int(y) + 3].any(0)) for y in best]
            lo, hi = [e[0] for e in ends], [e[-1] for e in ends]
            if max(lo) - min(lo) > 12 or max(hi) - min(hi) > 12 or min(hi) - max(lo) < 90: i += 1; continue
            out.append(best); i = next((k for k, y in enumerate(ys) if y > best[-1]), len(ys))
        else: i += 1
    return out


def staves(im, want=None):
    """Yield (array scaled to SP, y of the top line, number of strings)."""
    a = np.asarray(im); found = find_staves(a)
    if want and found and len(found[-1]) == want - 1:
        g = found[-1]; step = (g[-1] - g[0]) / (len(g) - 1); y = round(g[-1] + step)
        if a.shape[0] - 2 <= y <= a.shape[0] + 3:      # the page cut off the bottom string: draw it again
            a = np.pad(a, ((0, y + 2 - a.shape[0]), (0, 0)), mode='edge'); xs = np.flatnonzero(a[round(g[0])] < 215)
            a[y, xs[0]:xs[-1] + 1] = 120; g.append(y); im = Image.fromarray(a)
    for k, g in enumerate(found):
        step = (g[-1] - g[0]) / (len(g) - 1)
        top = max(0, int(g[0] - 4.2 * step)) if k == 0 else int(max(found[k - 1][-1] + 2.9 * step, g[0] - 4.2 * step))
        bot = min(a.shape[0], int(g[-1] + 4.6 * step))
        scale = SP / step
        im2 = im.crop((0, top, im.width, bot))
        if abs(scale - 1) > .01:
            im2 = im2.resize((round(im2.width * scale), round(im2.height * scale)), Image.LANCZOS)
        else: scale = 1
        pad_top = 45
        c = np.full((im2.height + pad_top + 60, im2.width + LEFT + 20), 255, np.uint8)
        c[pad_top:pad_top + im2.height, LEFT:LEFT + im2.width] = np.asarray(im2)
        y0 = (g[0] - top + .5) * scale - .5 + pad_top
        yield c, y0, len(g)


# ---------- glyphs ----------
class Reader:
    """Matches fret numbers against drawings of 0-29 and X; two-digit frets use a wider window."""
    def __init__(self):
        self.rests = rest_shapes()
        self.sets = [self.build([str(d) for d in range(10)] + ['X'], 6), self.build([str(d) for d in range(10, 30)], 10)]

    @staticmethod
    def build(glyphs, half):
        mat, W = [], 2 * half + 1
        fonts = [ImageFont.truetype(str(HERE / 'Roboto-Bold.ttf'), round(z * 8)) for z in ((14, 15) if half == 10 else (14, 14.5, 15))]
        for g in glyphs:
            for f in fonts:
                b = f.getbbox(g); w, h = b[2] - b[0], b[3] - b[1]
                for px in range(0, 8, 2):
                    for py in range(0, 8, 2):
                        im = Image.new('L', (W * 8, 15 * 8), 255)
                        ImageDraw.Draw(im).text(((W * 8 - w) / 2 - b[0] + px - 4, (15 * 8 - h) / 2 - b[1] + py - 4), g, font=f, fill=0)
                        v = 255 - np.asarray(im.resize((W, 15), Image.BOX)).astype(float)
                        v -= v.mean(); mat.append((v / np.linalg.norm(v)).ravel())
        return half, glyphs, np.array(mat, np.float32)

    def one(self, ink, x, y):
        """Best fret centred near (x, y): (score, text, lead over the runner-up)."""
        res = []
        col = ink[y - 5:y + 6, max(0, x - 10):x + 11].max(0) > 90
        if len(col) < 21 or not col[7:14].any(): return 0, '', 0
        for half, lab, mat in self.sets:
            # only try two digits where there is ink well out on both sides
            if half == 10 and not (col[2:7].any() and col[14:19].any()): continue
            wins = []
            for dy in (-1, 0, 1):
                for dx in (-1, 0, 1):
                    w = ink[y + dy - 7:y + dy + 8, x + dx - half:x + dx + half + 1]
                    if x + dx - half < 0 or w.shape != (15, 2 * half + 1): continue
                    v = w - w.mean(); nrm = np.linalg.norm(v)
                    if nrm > 150: wins.append((v / nrm).ravel())
            if not wins: continue
            sc = (mat @ np.array(wins, np.float32).T).reshape(len(lab), -1).max(1)
            a, b = np.argsort(sc)[:-3:-1]; res.append((float(sc[a]), lab[a], float(sc[a] - sc[b])))
        return max(res, default=(0, '', 0))


def shape(m, size=(12, 24)):
    v = np.asarray(Image.fromarray(np.clip(m, 0, 255).astype(np.uint8)).resize(size, Image.BOX if m.shape[0] > size[1] else Image.BILINEAR)).astype(float)
    v = v - v.mean(); return v / (np.linalg.norm(v) or 1)


def rest_shapes():
    f = ImageFont.truetype(str(HERE / 'Bravura.otf'), 38 * 6); out = []
    for ch, d in (('\ue4e5', F(1)), ('\ue4e6', F(1, 2)), ('\ue4e7', F(1, 4)), ('\ue4e8', F(1, 8))):
        im = Image.new('L', (400, 900), 0); ImageDraw.Draw(im).text((100, 450), ch, font=f, fill=255, anchor='ls')
        x0, y0, x1, y1 = im.getbbox(); out.append((d, (y1 - y0) / 6, (x1 - x0) / 6, shape(np.asarray(im)[y0:y1, x0:x1])))
    return out


def find_rests(left, clean, yi, shapes):
    """Rests in what remains inside the staff: [(x, duration or None for a whole bar, box)]."""
    out = []; r0, r1 = yi[0] + 3, yi[-1] - 2
    for s, e in runs(left[r0:r1].any(0)):
        if not 4 <= e - s <= 18: continue
        rows = np.flatnonzero(left[r0:r1, s:e].any(1)); a, b = r0 + rows[0], r0 + rows[-1] + 1; h, w = b - a, e - s
        box = (a, b, s, e); full = left[a:b, s:e].mean()
        if h <= 8 and w >= 8 and full > .75:
            y = min(yi, key=lambda q: min(abs(b - q), abs(a - q)))
            # a half rest sits on its line, a whole rest hangs under it
            out.append(((s + e - 1) / 2, F(2) if abs(b - y) < abs(a - y) else None, box)); continue
        if h < 12: continue
        v = shape(clean[a:b, s:e]); best = max((float((v * t).sum()) - 1.2 * abs(np.log(h / th)) , d) for d, th, tw, t in shapes)
        if best[0] > .45: out.append(((s + e - 1) / 2, best[1], box))
    return out


def serif_number(ink, box):
    """Read the bold serif digits of tempo marks and rests by overall shape."""
    font = next((f for f in ('/usr/share/fonts/urw-base35/C059-Bold.otf', '/usr/share/fonts/dejavu-serif-fonts/DejaVuSerif-Bold.ttf',
                             '/usr/share/fonts/liberation-serif-fonts/LiberationSerif-Bold.ttf') if os.path.exists(f)), None)
    if not font: return None
    def norm(m):
        r, c = np.flatnonzero(m.max(1) > 90), np.flatnonzero(m.max(0) > 90)
        if not len(r) or not len(c): return None
        m = m[r[0]:r[-1] + 1, c[0]:c[-1] + 1]
        v = np.asarray(Image.fromarray(m.astype(np.uint8)).resize((16, 24), Image.BILINEAR)).astype(float)
        v -= v.mean(); return v / (np.linalg.norm(v) or 1), m.shape[1] / m.shape[0]
    f = ImageFont.truetype(font, 60); tpl = []
    for d in '0123456789':
        im = Image.new('L', (80, 90), 0); ImageDraw.Draw(im).text((10, 5), d, font=f, fill=255); tpl.append([norm(np.asarray(im))])
    f = ImageFont.truetype(str(HERE / 'Bravura.otf'), 100)      # the big digits over long rests are music-font digits
    for d in range(10):
        im = Image.new('L', (160, 240), 0); ImageDraw.Draw(im).text((40, 120), chr(0xE080 + d), font=f, fill=255, anchor='ls'); tpl[d].append(norm(np.asarray(im)))
    y0, y1, x0, x1 = box; s = ''
    for a, b in runs(ink[y0:y1, x0:x1].max(0) > 90):
        if b - a < 3: continue
        n = norm(ink[y0:y1, x0 + a:x0 + b])
        if n is None: return None
        sc = [max(float((n[0] * t[0]).sum()) - .3 * abs(n[1] - t[1]) for t in ts) for ts in tpl]
        if max(sc) < .55: return None
        s += str(int(np.argmax(sc)))
    return int(s) if s else None


def flat(m):
    v = np.asarray(Image.fromarray(np.clip(m, 0, 255).astype(np.uint8)).resize((32, 16), Image.BILINEAR)).astype(float)
    v -= v.mean(); return v / (np.linalg.norm(v) or 1)


_text = {}
def text_shapes(words_):
    """Each text drawn in several typefaces: [(text, shape, width / height)]."""
    if words_ not in _text:
        fonts = [str(HERE / 'Roboto-Bold.ttf')] + [f for f in ('/usr/share/fonts/urw-base35/C059-Bold.otf', '/usr/share/fonts/urw-base35/C059-Italic.otf', '/usr/share/fonts/urw-base35/C059-BdIta.otf',
            '/usr/share/fonts/urw-base35/C059-Roman.otf', '/usr/share/fonts/urw-base35/NimbusSans-Regular.otf', '/usr/share/fonts/urw-base35/NimbusSans-Bold.otf',
            '/usr/share/fonts/urw-base35/NimbusSans-Italic.otf', '/usr/share/fonts/urw-base35/NimbusRoman-Italic.otf', '/usr/share/fonts/urw-base35/NimbusRoman-BoldItalic.otf') if os.path.exists(f)]
        out = []
        for w in words_:
            for f in fonts:
                im = Image.new('L', (400, 120), 0); ImageDraw.Draw(im).text((20, 20), w, font=ImageFont.truetype(f, 60), fill=255); x0, y0, x1, y1 = im.getbbox()
                out.append((w, flat(np.asarray(im)[y0:y1, x0:x1]), (x1 - x0) / (y1 - y0)))
            if len(w) == 1 and w.isdigit():
                for ch in (0xE080, 0xE880):
                    im = Image.new('L', (400, 300), 0); ImageDraw.Draw(im).text((100, 200), chr(ch + int(w)), font=ImageFont.truetype(str(HERE / 'Bravura.otf'), 100), fill=255, anchor='ls'); x0, y0, x1, y1 = im.getbbox()
                    out.append((w, flat(np.asarray(im)[y0:y1, x0:x1]), (x1 - x0) / (y1 - y0)))
        _text[words_] = out
    return _text[words_]


def read_text(ink, box, words_, need, sure=True):
    y0, y1, x0, x1 = (int(v) for v in box); m = ink[y0:y1, x0:x1]
    if m.size == 0: return None
    r, c = np.flatnonzero(m.max(1) > 90), np.flatnonzero(m.max(0) > 90)
    if len(r) < 5 or len(c) < 2: return None
    m = m[r[0]:r[-1] + 1, c[0]:c[-1] + 1]; v = flat(m); ar = m.shape[1] / m.shape[0]; best = {}
    for w, t, a in text_shapes(words_): best[w] = max(best.get(w, -9), float((v * t).sum()) - .6 * abs(np.log(ar / a)))
    top = sorted(best, key=best.get)[::-1]
    lead = best[top[0]] - best[top[1]]
    if not sure: return top[0] if best[top[0]] >= need else None
    return top[0] if (best[top[0]] >= need and lead > .03) or (best[top[0]] >= .55 and lead > .12) else None      # small print is blurred: far ahead is good too


def small_number(ink, box):
    s = read_text(ink, box, tuple('123456789'), .72)
    return int(s) if s else None


def bend_size(ink, x, tip):
    """The text just over a bend arrow, in half steps, or None."""
    x, tip = int(round(x)), int(tip); z = ink[max(0, tip - 20):tip - 1] > 100
    rows = [r for r in runs(z[:, max(0, x - 12):x + 13].any(1)) if r[1] - r[0] >= 5]
    if not rows: return None
    a, b = rows[-1]; on = z[a:b].any(0); s = e = x
    near = np.flatnonzero(on[max(0, x - 12):x + 13])
    if not len(near): return None
    s = e = max(0, x - 12) + int(near[np.argmin(abs(near - 12))])
    while s > 0 and on[max(0, s - 9):s].any(): s -= 1
    while e < len(on) - 1 and on[e + 1:e + 10].any(): e += 1
    if e - s > 40: return None
    y = max(0, tip - 20)
    return BENDS.get(read_text(ink, (y + a, y + b, s, e + 1), tuple(BENDS), .62))


def times_played(ink, x, top):
    """'x3' or '3x' over a repeat's bar line."""
    x = int(x); z = ink[max(0, top - 26):top - 3, max(0, x - 34):x + 14] > 110
    g = [(p, q) for p, q in runs(z.any(0)) if q - p >= 3]; got = []
    for p, q in g:
        r = np.flatnonzero(z[:, p:q].any(1)); box = (max(0, top - 26) + r[0], max(0, top - 26) + r[-1] + 1, max(0, x - 34) + p, max(0, x - 34) + q)
        if q - p >= 11:                         # letters that touch
            w = read_text(ink, box, tuple(f'x{n}' for n in range(2, 10)) + tuple(f'{n}x' for n in range(2, 10)), .6)
            if w: return int(w.strip('x'))
        got.append((read_text(ink, box, tuple('23456789x'), .72), r[-1] + 1 - r[0], p, q))
    for a, b in zip(got, got[1:]):
        if b[2] - a[3] > 5: continue
        for n, o in ((a, b), (b, a)):          # beside the number stands an x, or at least a lower letter
            if n[0] and n[0] != 'x' and (o[0] == 'x' or not o[0] and .5 * n[1] < o[1] < .85 * n[1]): return int(n[0])
    return None


# ---------- one staff ----------
def read_staff(img, y0, n, rd, dbg):
    ink = 255 - img.astype(float)
    ly = [y0 + SP * i for i in range(n)]
    yi = [int(round(y)) for y in ly]
    top, bot = yi[0], yi[-1]
    # bar lines: dark from top line to bottom line
    solid = (ink[top + 1:bot, :] > 60).mean(0) > .97
    bars = [(s, e) for s, e in runs(solid)]
    merged = []
    for s, e in bars:
        if merged and s - merged[-1][1] < 9: merged[-1] = (merged[-1][0], e)
        else: merged.append((s, e))
    barx = [(s + e) / 2 for s, e in merged]
    # erase the string lines, then look for glyphs on each string
    clean = ink.copy()
    for y in yi:
        for r in range(y - 2, y + 3):
            # a string line pixel has light pixels 3 and 4 rows above and below
            thin = (ink[y - 4] < 25) & (ink[y + 4] < 25) & (ink[y - 3] < 25) & (ink[y + 3] < 25)
            clean[r, thin] = 0
    for s, e in merged: clean[top - 2:bot + 3, max(0, s - 1):e + 1] = 0
    # stems: thin verticals below the staff
    a, b = bot + 11, bot + 25
    st = (ink[a:b] > 40).mean(0) > .95
    stems = [(s + e - 1) / 2 for s, e in runs(st) if e - s <= 3]
    # half notes have only the lower half of a stem
    low = ((ink[bot + 28:bot + 36] > 40).mean(0) > .95) & (ink[bot + 11:bot + 22] < 40).all(0)
    halves = [(s + e - 1) / 2 for s, e in runs(low) if e - s <= 2 and not (ink[bot + 28:bot + 36, max(0, s - 5):s - 1] > 60).any() and not (ink[bot + 28:bot + 36, e + 1:e + 4] > 60).any()]
    halves = [x for x in halves if all(abs(x - q) > 6 for q in stems)]
    notes, odd = [], []
    for si, y in enumerate(yi):
        prof = clean[y - 5:y + 6].max(0) > 90
        cand = [x for s, e in runs(prof) for x in ([(s + e - 1) / 2] if e - s <= 11 else range(s + 3, e - 2, 2))]
        # try stems first: every stemmed note is centred on its stem
        xs = sorted(set([int(round(x)) for x in stems + halves] + [int(round(x)) for x in cand]))
        hits = []
        for x in xs:
            if x < 8 or x > img.shape[1] - 9: continue
            sc, g, lead = rd.one(clean, x, y)
            if sc >= .80: hits.append((sc, x, g, lead))
        keep = []
        for h in sorted(hits, key=lambda q: (len(q[2]) == 2 and q[0] > .87, q[0]), reverse=True):   # a clear '12' beats the '1' and '2' in it
            wide = lambda q: 12 if len(q[2]) == 2 else 5
            if all(abs(h[1] - k[1]) > max(wide(h), wide(k)) for k in keep): keep.append(h)
        for sc, x, g, lead in sorted(keep, key=lambda h: h[1]):
            notes.append([x, si, None if g == 'X' else int(g), sc, lead, {}])
    # group into beats
    cols = []
    for x in stems:
        cols.append({'x': x, 'stem': True, 'half': False, 'notes': []})
    for x in halves: cols.append({'x': x, 'stem': True, 'half': True, 'notes': []})
    for nt in notes:
        c = min(cols, key=lambda c: abs(c['x'] - nt[0]), default=None)
        if c is None or abs(c['x'] - nt[0]) > 5:
            c = {'x': nt[0], 'stem': False, 'half': False, 'notes': []}; cols.append(c)
        c['notes'].append(nt)
    # the curl of a flag can look like a second stem; lyrics can look like half notes
    noted = [c['x'] for c in cols if c['notes']]
    cols = [c for c in cols if c['notes'] or not (c['half'] or any(0 < c['x'] - x < 14 for x in noted))]
    cols.sort(key=lambda c: c['x'])
    used = np.zeros_like(ink, bool)
    used[:, :LEFT] = True
    for c in cols:
        x = int(round(c['x'])); c['warn'] = []
        c['tie'] = c['rest'] = False
        S = [t[1] for t in c['notes']]
        for t in c['notes']:
            used[yi[t[1]] - 8:yi[t[1]] + 9, x - 9:x + 10] = True
            if t[4] < .03: c['warn'].append(f'unsure fret {"X" if t[2] is None else t[2]} on string {t[1] + 1}')
        # brackets
        c['ghost'] = False
        if S:
            r0, r1 = yi[min(S)] - 5, yi[max(S)] + 6
            def side(p, q):
                w = clean[r0:r1, max(0, p):q]
                return w.size and (w.max(1) > 50).mean() > .75
            c['ghost'] = bool(side(x - 17, x - 7) and side(x + 8, x + 18))
            if c['ghost']: used[r0 - 7:r1 + 7, x - 19:x + 20] = True
        # staccato dot just above the staff
        c['stacc'] = False
        if S and 0 not in S:
            w = ink[top - 9:top - 2, x - 3:x + 5] > 110
            c['stacc'] = bool(3 <= w.sum() <= 16 and not (ink[top - 9:top - 2, x - 7:x - 4] > 110).any() and not (ink[top - 9:top - 2, x + 6:x + 9] > 110).any())
        # rhythm
        if not c['stem']: c['dur'] = F(4)
        elif c['half']:
            sx = int(c['x']); d = ink[bot + 24:bot + 38, sx + 4:sx + 14] > 120
            c['dur'] = F(3) if 4 <= d.sum() <= 30 and d.any(1).sum() <= 6 and d.any(0).sum() <= 6 else F(2)
        else:
            def beams(p, q):
                w = ink[bot + 12:bot + 42, p:q]
                return sum(1 for s, e in runs((w > 120).all(1)) if e - s >= 2)
            sx = c['x']
            nb = max(beams(int(sx) + 3, int(sx) + 7), beams(int(np.ceil(sx)) - 6, int(np.ceil(sx)) - 2))
            colm = ink[bot + 10:bot + 42, int(sx):int(np.ceil(sx)) + 1].max(1) > 40
            length = max([e - s for s, e in runs(colm)] or [0])
            c['dur'] = F(1, 2 ** nb)
            if nb == 0:
                if length < 22: c['dur'] = F(2)
                r = ink[bot + 10:bot + 42, int(sx) + 3:int(sx) + 9] > 60
                if r.sum() > 14 and r.any(1).sum() > 7:
                    tails = max(len([1 for s, e in runs(r[:, k]) if e - s >= 2]) for k in range(1, 5))
                    c['dur'] = F(1, 2 ** max(1, min(3, tails)))
            d = ink[bot + 10:bot + 22, int(sx) + (4 if nb or c['dur'] >= 1 else 14):int(sx) + (14 if nb or c['dur'] >= 1 else 23)] > 120
            if 4 <= d.sum() <= 30 and d.any(1).sum() <= 6 and d.any(0).sum() <= 6: c['dur'] *= F(3, 2)
    # brackets, stems and glyphs aside, what ink is left inside the staff?
    pg = marks.Page(ink, clean, yi, used)
    dots = [marks.repeat_dots(pg, s, e) for s, e in merged]
    lost = marks.bends(pg, cols, lambda x, y: bend_size(ink, x, y))
    marks.slides_and_slurs(pg, cols)
    used |= pg.erase
    left = (clean > 110) & ~used
    left[:top - 3] = False; left[bot + 4:] = False
    unclaimed = left.copy()
    rests = find_rests(left, clean, yi, rd.rests)
    for x, d, (r0, r1, s, e) in rests:
        left[r0 - 1:r1 + 1, s - 1:e + 1] = False
        dot = left[r0 - 2:r1 + 2, e + 1:e + 9]
        if d and 4 <= dot.sum() <= 25 and dot.any(1).sum() <= 6: d = d * F(3, 2); left[r0 - 2:r1 + 2, e + 1:e + 9] = False
        cols.append({'x': x, 'stem': False, 'half': False, 'notes': [], 'rest': True, 'whole': d is None, 'dur': d or F(4), 'ghost': False, 'stacc': False, 'tie': False, 'warn': []})
    cols.sort(key=lambda c: c['x'])
    # ties: curves that run all the way from the beat before (at the start of a line only their ends show)
    arcs = (clean > 45) & ~used; arcs[:top - 9] = False; arcs[bot + 14:] = False
    for c in cols: c['br'] = c['ghost']
    for i, c in enumerate(cols):
        if c['rest'] or not (c['ghost'] or not c['notes']): continue
        x = int(c['x']); before = cols[i - 1] if i else None
        if before is None: c['tie'] = bool(arcs[:, max(LEFT + 2, x - 19):x - 8].any()) or (clean[:, LEFT + 2:x - 12] > 60).any()
        elif not before['rest']:
            p, q = int(before['x']) + (20 if before['br'] else 11), x - (20 if c['ghost'] else 4)
            c['tie'] = bool(q > p + 1 and arcs[:, p:q].any(0).mean() > .55)
            if c['tie']: left[:, p - 4:q + 5] = False
        if c['tie']: c['ghost'] = False; left[:, max(0, x - 22):x - 6] = False
        elif not c['notes']: c['warn'].append('stem without a readable note')
    # curves leaving the last beat of the line
    if cols and not cols[-1]['rest']:
        x = int(cols[-1]['x']); tail = arcs[:, x + 11:-26]
        if tail.shape[1] > 8 and tail.any(0).mean() > .7: left[:, x + 6:] = False
    pg.free = np.where(used | (unclaimed & ~left), 0, clean); pg.near = {}; pg.hidden |= used
    marks.stubs(pg, cols); left &= ~pg.erase
    # cut into bars
    edges = barx[:]
    first = int(np.flatnonzero((np.array([ink[y - 1:y + 2].max(0) for y in yi]) > 25).sum(0) >= n - 1)[0])
    if not edges or edges[0] > first + 8: edges = [first] + edges
    # a line may stop at the page edge without a bar line: end it where the string lines end
    end = int(np.flatnonzero((np.array([ink[y - 1:y + 2].max(0) for y in yi]) > 25).sum(0) >= n - 1)[-1])
    open_end = end - edges[-1] > 12
    if open_end: edges.append(end)
    out = []
    for p, q in zip(edges, edges[1:]):
        bc = [c for c in cols if p < c['x'] < q]
        lf = left[:, int(p) + 3:int(q) - 2]
        if not bc:
            wide = max([e - s for row in lf[top:bot] for s, e in runs(row)] or [0])
            if wide > max(30, .5 * (q - p)):    # thick horizontal bar = multi-bar rest
                num = serif_number(ink, (top - 25, top - 3, int((p + q) / 2) - 16, int((p + q) / 2) + 16))
                out.append({'rest': num or 1, 'beats': [], 'warn': [f'multi-bar rest read as {num} bars'] if num else ['multi-bar rest, length NOT readable'], 'sig': False, 'extra': 0, 'span': (p, q)})
            elif q - p > (90 if open_end and q == end else 40):
                out.append({'rest': 1, 'beats': [], 'warn': ['bar without notes, taken as a rest'] if lf.sum() > 12 else [], 'sig': False, 'extra': 0, 'span': (p, q)})
            continue
        # ink before the first beat is a clef or time signature, not an unread mark
        fx = int(bc[0]['x'] - p) - 12
        rows = np.flatnonzero(lf[:, :max(0, fx)].any(1)); sig = bool(len(rows) and rows[-1] - rows[0] > 1.8 * SP)
        out.append({'rest': 0, 'beats': bc, 'warn': [], 'sig': sig, 'extra': int(lf[:, max(0, fx):].sum()), 'span': (p, q)})
    # tuplet numbers, repeats and endings belong to whole bars
    tup = marks.tuplet_numbers(pg, lambda box: int(read_text(ink, box, tuple('123456789'), .5, False) or 0))      # apply_tuplets checks them against the bar
    ends = marks.endings(pg, edges, lambda box: small_number(ink, box))
    for b in out:
        p, q = b.pop('span')
        b['tup'] = [t for t in tup if p < t[0] < q]
        if any(p < x < q for x in lost): b['warn'].append('has an arrow that was not read')
        for (s, e), (l, rt) in zip(merged, dots):
            if rt and abs((s + e) / 2 - p) < 1: b['start'] = True
            if l and abs((s + e) / 2 - q) < 1:
                b['end'] = times_played(ink, e, top) or 2
        for s, e, nums in ends:
            if min(e, q) - max(s, p) > .5 * (q - p): b['alt'] = nums or set(); b['alt_new'] = abs(s - p) <= 7
    tempo = None
    # tempo mark: "= NN" above the staff
    z = ink[max(0, top - 30):top - 6]
    for s, e in runs(z.max(0) > 120):
        if 5 <= e - s <= 12:
            rows = runs((z[:, s:e] > 100).mean(1) > .8)
            if len(rows) == 2 and all(q - p <= 3 for p, q in rows) and (z[:, s:e].max(1) > 100).sum() <= 8:
                y = max(0, top - 30) + int((rows[0][0] + rows[1][1]) / 2)
                tempo = serif_number(ink, (y - 8, y + 9, e + 1, e + 42)); break
    return out, tempo, ink


# ---------- ties ----------
def link_ties(bars):
    """Give tied beats their notes and mark which strings ring on into the next beat."""
    prev = None
    for b in bars:
        for c in b['beats']:
            if c['tie']:
                src = {t[1]: t for t in prev['notes']} if prev else {}
                if not c['notes']: c['notes'] = [t[:5] + [{}] for t in src.values()]
                same = c['notes'] and all(t[1] in src and src[t[1]][2] == t[2] for t in c['notes'])
                if same: prev['origin'] = {t[1] for t in c['notes']}
                else: c['tie'] = False; c['warn'].append('tie that does not match the chord before it')
            prev = c


def fix_endings(bars):
    """An ending goes on over the next line, and one whose number is unreadable follows the one before."""
    last = 0
    for i, b in enumerate(bars):
        if 'alt' not in b: last = 0; continue
        if not b['alt']:
            b['alt'] = {last + 1} if b.get('alt_new') or not last else set(bars[i - 1]['alt'])
            if b.get('alt_new'): b['warn'].append(f'ending without a readable number, taken as ending {last + 1}')
        last = max(b['alt'])
    if any(b.get('end') for b in bars): return
    for b in bars:
        if b.get('start'): b['warn'].append('repeat that starts but never ends, played once')


# ---------- Guitar Pro ----------
def cd(s): return '<![CDATA[' + s.replace(']]>', '') + ']]>'


def gp_diagrams(bars, ns):
    """The chord boxes of the track, and a number for each shape: ({shape: id}, xml)."""
    ids, xml = {}, ''; hand = {1: 'Index', 2: 'Middle', 3: 'Rank', 4: 'Pinky'}      # Guitar Pro's own word for the ring finger
    for b in bars:
        for c in b['beats']:
            h = c.get('shape'); k = h and (h['name'], tuple(h['frets']))
            if not h or not h['first'] or k in ids: continue
            on = [f for f in h['frets'] if f > 0]; base = min(on) - 1 if on and max(on) > 4 and 0 not in h['frets'] else 0; i = ids[k] = len(ids)
            pos = ''.join(f'<Position finger="{hand[g]}" fret="{f - base}" string="{s}"/>' for s, (f, g) in enumerate(zip(h['frets'], h['fingers'])) if g > 0)
            show = ''.join(f'<Property name="{p}" type="bool" value="true"/>' for p in ('ShowName', 'ShowDiagram', 'ShowFingering'))
            xml += (f'<Item id="{i}" name="{escape(h["name"], {chr(34): "&quot;"})}"><Diagram stringCount="{ns}" fretCount="{max(5, max(on, default=0) - base)}" baseFret="{base}">'
                    + ''.join(f'<Fret string="{s}" fret="{f - base}"/>' for s, f in enumerate(h['frets']) if f >= 0) + f'<Fingering>{pos}</Fingering>{show}</Diagram></Item>')
    return ids, f'<Property name="DiagramCollection"><Items>{xml}</Items></Property>' if ids else ''


def gp_marks(fx):
    """Hammer-ons, slides and bends as Guitar Pro note properties."""
    on = lambda n: f'<Property name="{n}"><Enable/></Property>'
    s = (on('HopoOrigin') if fx.get('hopo') else '') + (on('HopoDestination') if fx.get('from') else '')
    flags = {'shift': 1, 'legato': 2}.get(fx.get('slide'), 0) + {'down': 4, 'up': 8}.get(fx.get('out'), 0) + {'below': 16, 'above': 32}.get(fx.get('in'), 0)
    if flags: s += f'<Property name="Slide"><Flags>{flags}</Flags></Property>'
    b = fx.get('bend')
    if b:
        v = b['to'] * 50; pts = {'OriginValue': v if b['pre'] else 0, 'OriginOffset': 0}       # 100 is a whole step
        if b.get('release'): pts.update(MiddleValue=v, MiddleOffset1=25, MiddleOffset2=50, DestinationValue=0, DestinationOffset=100)
        else: pts.update(DestinationValue=v, DestinationOffset=100 if b['pre'] else 50)
        s += on('Bended') + ''.join(f'<Property name="Bend{k}"><Float>{x:.6f}</Float></Property>' for k, x in pts.items())
    return s


def write_gp(path, bars, tuning, tempo, title, artist, sections, name):
    rh, rid, B, V, Be, No, MB = {}, [], [], [], [], [], []
    def rhythm(c):
        k = (c.get('base', c['dur']), c.get('tup')) if c else (F(4), None)
        if k not in rh:
            nm, dot = NAMES[k[0]]; rh[k] = len(rid)
            rid.append(f'<Rhythm id="{rh[k]}"><NoteValue>{nm}</NoteValue>' + ('<AugmentationDot count="1"/>' if dot else '') + (f'<PrimaryTuplet num="{k[1][0]}" den="{k[1][1]}"/>' if k[1] else '') + '</Rhythm>') if k[1] else rid.append(
                f'<Rhythm id="{rh[k]}">' + ('<AugmentationDot count="1"/>' if dot else '') + f'<NoteValue>{nm}</NoteValue></Rhythm>')
        return rh[k]
    steps = [('C', ''), ('D', 'b'), ('D', ''), ('E', 'b'), ('E', ''), ('F', ''), ('G', 'b'), ('G', ''), ('A', 'b'), ('A', ''), ('B', 'b'), ('B', '')]
    ns = len(tuning); boxes, diagrams = gp_diagrams(bars, ns)
    for i, b in enumerate(bars):
        ids = []
        for c in b['beats'] or [None]:
            bid = len(Be); ids.append(bid)
            if c is None or not c['notes']:
                Be.append(f'<Beat id="{bid}"><Dynamic>MF</Dynamic><Rhythm ref="{rhythm(c)}"/></Beat>'); continue
            nid = []
            for _, s, fret, _, _, fx in sorted(c['notes'], key=lambda t: -t[1]):
                st = ns - 1 - s; midi = tuning[st] + (fret or 0); k = len(No); nid.append(k)
                stp, acc = steps[midi % 12]
                pit = f'<Pitch><Step>{stp}</Step><Accidental>{acc}</Accidental><Octave>{midi // 12 - 1}</Octave></Pitch>'
                nx = c.get('origin', ()); tie = (f'<Tie origin="{str(s in nx).lower()}" destination="{str(bool(c["tie"])).lower()}"/>') if c['tie'] or s in nx else ''
                No.append(f'<Note id="{k}">' + tie + ('<AntiAccent>Normal</AntiAccent>' if c['ghost'] else '') + ('<Accent>1</Accent>' if c['stacc'] else '')
                          + f'<Properties><Property name="ConcertPitch">{pit}</Property><Property name="Fret"><Fret>{fret or 0}</Fret></Property>'
                          + f'<Property name="Midi"><Number>{midi}</Number></Property>' + ('<Property name="Muted"><Enable/></Property>' if fret is None else '') + gp_marks(fx)
                          + f'<Property name="String"><String>{st}</String></Property><Property name="TransposedPitch">{pit}</Property></Properties></Note>')
            h = c.get('shape'); box = f'<Chord>{boxes[h["name"], tuple(h["frets"])]}</Chord>' if h and h['first'] else ''
            Be.append(f'<Beat id="{bid}"><Dynamic>MF</Dynamic><Rhythm ref="{rhythm(c)}"/>{box}<Notes>{" ".join(map(str, nid))}</Notes></Beat>')
        V.append(f'<Voice id="{i}"><Beats>{" ".join(map(str, ids))}</Beats></Voice>')
        B.append(f'<Bar id="{i}"><Clef>{"F4" if ns < 6 else "G2"}</Clef><Voices>{i} -1 -1 -1</Voices></Bar>')
        MB.append(f'<MasterBar><Key><AccidentalCount>0</AccidentalCount><Mode>Major</Mode><TransposeAs>Sharps</TransposeAs></Key><Time>{b["time"][0]}/{b["time"][1]}</Time><Bars>{i}</Bars>'
                  + (f'<Repeat start="{str(bool(b.get("start"))).lower()}" end="{str(bool(b.get("end"))).lower()}" count="{b.get("end") or 0}"/>' if b.get('start') or b.get('end') else '')
                  + (f'<AlternateEndings>{" ".join(map(str, sorted(b["alt"])))}</AlternateEndings>' if b.get('alt') else '')
                  + (f'<Section><Letter>{cd("")}</Letter><Text>{cd(sections[i + 1])}</Text></Section>' if i + 1 in sections else '') + '</MasterBar>')
    bass = ns < 6; prog = 33 if bass else 27
    snd = f'Midi/{prog};{name};Factory'
    auto = lambda t, v: f'<Automation><Type>{t}</Type><Linear>false</Linear><Bar>0</Bar><Position>0</Position><Visible>true</Visible><Value>{v}</Value></Automation>'
    x = f'''<?xml version="1.0" encoding="utf-8"?>
<GPIF><GPVersion>8.1.3</GPVersion><GPRevision required="12024" recommended="13000">13007</GPRevision><Encoding><EncodingDescription>GP8</EncodingDescription></Encoding>
<Score><Title>{cd(title)}</Title><SubTitle></SubTitle><Artist>{cd(artist)}</Artist><Album></Album><ScoreSystemsDefaultLayout>4</ScoreSystemsDefaultLayout><ScoreSystemsLayout></ScoreSystemsLayout><ScoreZoomPolicy>Value</ScoreZoomPolicy><ScoreZoom>1</ScoreZoom><MultiVoice>0</MultiVoice></Score>
<MasterTrack><Tracks>0</Tracks><Automations>{auto("Tempo", f"{tempo} 2")}</Automations></MasterTrack>
<Tracks><Track id="0"><Name>{cd(name)}</Name><ShortName>{cd(name[:8])}</ShortName><Color>200 0 0</Color><SystemsDefautLayout>4</SystemsDefautLayout><SystemsLayout></SystemsLayout><PalmMute>0</PalmMute><PlayingStyle>StringedPick</PlayingStyle><UseOneChannelPerString/><IconId>{5 if bass else 4}</IconId>
<InstrumentSet><Name>Electric {"Bass" if bass else "Guitar"}</Name><Type>electric{"Bass" if bass else "Guitar"}</Type><LineCount>5</LineCount><Elements><Element><Name>Pitched</Name><Type>pitched</Type><SoundbankName></SoundbankName><Articulations><Articulation><Name></Name><StaffLine>0</StaffLine><Noteheads>noteheadBlack noteheadHalf noteheadWhole</Noteheads><TechniquePlacement>outside</TechniquePlacement><TechniqueSymbol></TechniqueSymbol><InputMidiNumbers></InputMidiNumbers><OutputRSESound></OutputRSESound><OutputMidiNumber>0</OutputMidiNumber></Articulation></Articulations></Element></Elements></InstrumentSet>
<Transpose><Chromatic>0</Chromatic><Octave>-1</Octave></Transpose><RSE><ChannelStrip version="E56"><Parameters>0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 0.5 1 0.5 0.5 0.8 0.5 0.5 0.5</Parameters></ChannelStrip></RSE><ForcedSound>-1</ForcedSound>
<MidiConnection><Port>0</Port><PrimaryChannel>0</PrimaryChannel><SecondaryChannel>1</SecondaryChannel><ForeOneChannelPerString>false</ForeOneChannelPerString></MidiConnection><PlaybackState>Default</PlaybackState><AudioEngineState>MIDI</AudioEngineState><Lyrics dispatched="true"></Lyrics>
<Staves><Staff><Properties><Property name="CapoFret"><Fret>0</Fret></Property><Property name="FretCount"><Fret>24</Fret></Property><Property name="Tuning"><Pitches>{" ".join(map(str, tuning))}</Pitches><Instrument>{"Bass" if bass else "Guitar"}</Instrument><Label></Label><LabelVisible>true</LabelVisible></Property>{diagrams}</Properties></Staff></Staves>
<Sounds><Sound><Name>{cd(name)}</Name><Label>{cd(name)}</Label><Path>Midi/{prog}</Path><Role>Factory</Role><MIDI><LSB>0</LSB><MSB>0</MSB><Program>{prog}</Program></MIDI></Sound></Sounds><Automations>{auto("Sound", cd(snd))}</Automations></Track></Tracks>
<MasterBars>{"".join(MB)}</MasterBars>
<Bars>{"".join(B)}</Bars>
<Voices>{"".join(V)}</Voices>
<Beats>{"".join(Be)}</Beats>
<Notes>{"".join(No)}</Notes>
<Rhythms>{"".join(rid)}</Rhythms></GPIF>'''
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('VERSION', (HERE / 'gp/VERSION').read_bytes())
        for f in ('BinaryStylesheet', 'LayoutConfiguration', 'PartConfiguration'): z.writestr('Content/' + f, (HERE / 'gp' / f).read_bytes())
        z.writestr('Content/score.gpif', x)


# ---------- options and text ----------
def quickrs_folder():
    """The first song folder in quickRS's own settings that exists, or None."""
    base = Path(os.environ.get('XDG_DATA_HOME') or Path.home() / '.local/share')
    try: dirs = json.loads((base / 'quickrs/config.json').read_text()).get('library_dirs') or []
    except (OSError, ValueError, AttributeError): return None
    return next((Path(d) for d in dirs if isinstance(d, str) and os.path.isdir(d) and os.access(d, os.W_OK)), None)


def words(s):
    """Don't-Dream_It's Over -> ' dont dream its over ', so spellings can be compared."""
    s = re.sub(r"['\u2018\u2019`]", '', s.lower()).replace('&', ' and ')
    return ' ' + ' '.join(re.findall(r'[^\W_]+', s)) + ' '


def find_song(folder, stem, title, artist):
    """Songs in the quickRS folder with the PDF's title (and artist, when known), best first."""
    want = [(words(title), words(artist))]
    if ' - ' in stem:                       # a PDF named 'Artist - Title'
        a, t = stem.split(' - ', 1); want.append((words(t), words(a)))
    want = [(t, re.sub(r'^ the (?=.)', ' ', a)) for t, a in want]      # 'The Beatles' also finds 'Beatles'
    out = []
    for f in sorted(folder.rglob('*')):
        if f.suffix.lower() not in ('.psarc', '.feedpak') or re.search(r'\((guitar|bass) tab(, click)?\)$', f.stem): continue
        w = words(f.stem)
        if w == words(stem) or any(t.strip() and t in w and (not a.strip() or a in w) for t, a in want):
            out.append((not re.search(r'_p$', f.stem), len(f.stem), f))
    return [f for *_, f in sorted(out)]


def parse_tuning(s, n):
    """Low to high note names, e.g. 'E A D G B E' or 'Eb Ab Db Gb Bb Eb'."""
    names = re.findall(r'([A-Ga-g])([#b♯♭]?)', s)
    if len(names) != n: return None
    base = TUNINGS[n]; out = []
    for (l, acc), ref in zip(names, base):
        pc = (PC[l.upper()] + (acc in '#♯' and acc != '') - (acc in 'b♭' and acc != '')) % 12
        out.append(ref + (pc - ref + 6) % 12 - 6)
    return out


def show(c):
    """The signs on a beat, for --dump."""
    return ''.join(f' <{t[1] + 1} ' + ' '.join(f'{k}:{v}' for k, v in t[5].items() if k != 'slur') + '>' for t in c['notes'] if t[5])


def main():
    ap = argparse.ArgumentParser(prog='tab2gp', description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('input', type=Path); ap.add_argument('-o', '--output', type=Path, help='default: next to the input, .gp')
    ap.add_argument('--title'); ap.add_argument('--artist')
    ap.add_argument('--tempo', type=int, help='beats per minute, if the page has none or it is misread')
    ap.add_argument('--tuning', help='low to high, e.g. "D A D G B E"')
    ap.add_argument('--time', default='4/4', help='time signature to start with (default 4/4)')
    ap.add_argument('--rests', help='lengths of multi-bar rests in order, e.g. "5,8"')
    ap.add_argument('--sections', help='e.g. "1=Intro,5=Verse 1,13=Chorus"')
    ap.add_argument('--track', default=None, help='track name'); ap.add_argument('--render', action='store_true', help='read rendered pages instead of the pictures inside the PDF')
    q = ap.add_argument_group('quickRS')
    q.add_argument('--song', type=Path, help='a .psarc or .feedpak of the same recording: use its audio and beat map')
    q.add_argument('--click', action='store_true', help='practise to a metronome, even if the song is in the quickRS folder')
    q.add_argument('--tone', choices=['clean', 'crunch', 'lead', 'acoustic', 'bass'], help='sound of the guitar that plays along in a click song (default clean)')
    q.add_argument('--click-only', action='store_true', help='leave that guitar out, so there is only the click')
    q.add_argument('--no-song', action='store_true', help='make only the .gp, nothing for quickRS')
    q.add_argument('--start-bar', type=int, help='with --song: the song bar where tab bar 1 falls, if it cannot be found')
    q.add_argument('--audio', type=Path, help='a recording to use instead of --song'); q.add_argument('--start', type=float, help='with --audio: second where tab bar 1 begins')
    q.add_argument('--feedpak', type=Path, help="where to save the .feedpak (default: quickRS's song folder)")
    ap.add_argument('--no-shapes', action='store_true', help='leave out the chord shapes over the tab')
    ap.add_argument('--force', action='store_true', help='overwrite the output file'); ap.add_argument('--dump', action='store_true', help='print every bar as read')
    o = ap.parse_args()
    if not o.input.is_file(): sys.exit(f'No such file: {o.input}')
    out = o.output or o.input.with_suffix('.gp')
    if out.exists() and not o.force: sys.exit(f'{out} already exists. Use --force to replace it, or -o for another name.')
    pak = None
    if o.song or o.audio:
        if (o.song and o.audio) or o.click: sys.exit('Use only one of --song, --audio and --click.')
        if o.audio and o.start is None: sys.exit('--audio also needs --start: the second where tab bar 1 begins.')
        if not (o.song or o.audio).exists(): sys.exit(f'No such file: {o.song or o.audio}')
    lost = [p for p in (('pdfimages', 'pdftoppm', 'pdftotext') if o.input.suffix.lower() == '.pdf' else ()) + (() if o.no_song else ('ffmpeg', 'ffprobe')) if not shutil.which(p)]
    if lost: sys.exit(f'tab2gp needs {", ".join(lost)}. On Fedora: sudo dnf install poppler-utils ffmpeg-free')
    text = ''
    if o.input.suffix.lower() == '.pdf':
        text = subprocess.run(['pdftotext', '-l', '1', '-layout', str(o.input), '-'], capture_output=True, text=True).stdout
    lines = [l.strip() for l in text.splitlines() if l.strip()]
    m = re.search(r'([^/]*?) (?:CHORDS|TABS?)\b.* by (.*?) @ Ultimate', lines[0] if lines else '')
    title = o.title or (lines[1] if m and len(lines) > 1 else o.input.stem); artist = o.artist or (m.group(2) if m else '')
    rd, bars, tempo, n = Reader(), [], o.tempo, None
    rests = [int(r) for r in o.rests.split(',')] if o.rests else []
    for im in load_images(o.input, o.render):
        found = list(staves(im, n))
        if not found and im.width > 300 and im.height > 60: print('! a picture in this file has no tab staff I could find; check that no line is missing')
        for img, y0, k in found:
            if n is None: n = k
            if k != n: print(f'! skipped a staff with {k} lines (expected {n})'); continue
            bs, t, _ = read_staff(img, y0, k, rd, None)
            tempo = tempo or t
            for b in bs:
                if b['rest'] and any('multi' in w for w in b['warn']) and rests: b['rest'] = rests.pop(0); b['warn'] = []
                bars += [b] + [{**b, 'warn': []} for _ in range(b['rest'] - 1)]
    if not bars: sys.exit('No tab staves found in this file.')
    link_ties(bars); fix_endings(bars)
    tl = re.search(r'Tuning:\s*(.+)', text)
    tuning = parse_tuning(o.tuning, n) if o.tuning else (parse_tuning(tl.group(1).split('  ')[0], n) if tl else None)
    if o.tuning and not tuning: sys.exit(f'--tuning needs {n} notes')
    notes = []
    if not tuning: tuning = TUNINGS[n]; notes.append('No tuning found on the page: standard tuning assumed.')
    if not tempo: tempo = 120; notes.append('No tempo found: 120 used. Set it with --tempo.')
    lib, songs, auto = quickrs_folder(), [o.song] if o.song else [], False
    if not (o.song or o.audio or o.no_song):
        songs = find_song(lib, o.input.stem, title, artist) if lib and not o.click else []; auto = True
        if not songs and not o.click: print('quickRS: no song with this title in ' + (str(lib) if lib else 'a quickRS folder') + ', so it gets a synth guitar and a metronome click. For the real thing, use --song or --audio.')
    click = auto and not songs
    if songs or o.audio or click:
        pak, taken = o.feedpak, None
        if not pak:
            if not lib: print("! quickRS's song folder was not found, so the song is saved next to the .gp file")
            safe = re.sub(r'[/\\:*?"<>|]+', '-', (f'{artist} - ' if artist else '') + title).strip(' .')
            pak = (lib or out.parent) / f'{safe} ({"bass" if n < 6 else "guitar"} tab{", click" if click else ""}).feedpak'
            taken = next((f for f in pak.parent.glob('*.feedpak') if words(f.stem) == words(pak.stem)), None)
            pak = taken or pak            # the same name spelled differently is the same song
        if pak.exists() and not o.force:
            if not auto: sys.exit(f'{pak} already exists, nothing was written. Use --force to replace it, or --feedpak for another name.')
            print(f'quickRS: {pak.name} is already in your songs, so it was left alone (--force replaces it).'); pak = None
    cur = tuple(int(v) for v in o.time.split('/')); warn = []
    for i, b in enumerate(bars, 1):
        w = list(b['warn'])
        if b['beats']:
            want = F(cur[0] * 4, cur[1])
            if len(b['beats']) == 1 and b['beats'][0].get('whole'): b['beats'] = []; b['time'] = cur; continue
            marks.apply_tuplets(b, want); tot = sum(c['dur'] for c in b['beats'])
            if tot != want:
                s = tot * cur[1] / 4
                if b['sig'] and s.denominator == 1: cur = (int(s), cur[1]); w.append(f'time signature changes to {cur[0]}/{cur[1]}')
                else: w.append(f'rhythm adds up to {float(tot):g} beats, not {float(want):g}')
            for j, c in enumerate(b['beats'], 1): w += [f'beat {j}: {t}' for t in c['warn']]
            if b['extra'] > 12: w.append('has a mark that was not read')
        b['time'] = cur
        if w: warn.append((i, w))
        if o.dump:
            print(i, '%d/%d' % cur, 'rest' if not b['beats'] else ('|: ' if b.get('start') else '') + (f'[{sorted(b["alt"])}] ' if b.get('alt') else '') + (f'(x{b["end"]}) ' if b.get('end') else '') + ' | '.join(
                ('r' if c['rest'] else 't' if c['tie'] else 'g' if c['ghost'] else '') + ('.' if c['stacc'] else '') + ','.join(f'{t[1] + 1}:{"x" if t[2] is None else t[2]}' for t in sorted(c['notes'], key=lambda t: -t[1])) + f'={c["dur"]}' + show(c) for c in b['beats']))
    sec = {int(k): v.strip() for k, v in (p.split('=', 1) for p in o.sections.split(','))} if o.sections else {}
    if not o.no_shapes: shapes.label(bars, tuning)
    write_gp(out, bars, tuning, tempo, title, artist, sec, o.track or ('Bass' if n < 6 else 'Guitar'))
    order = marks.play_order(bars); played = [bars[i] for i in order]
    beats = sum(F(b['time'][0] * 4, b['time'][1]) for b in played); secs = int(beats * 60 / tempo)
    print(f'{title}' + (f' - {artist}' if artist else '')); print(f'{len(bars)} bars, tempo {tempo}, {n} strings, about {secs // 60}:{secs % 60:02d} long')
    for t in notes: print('! ' + t)
    fx = [t[5] for b in bars for c in b['beats'] for t in c['notes']]; count = {'hammer-ons': sum(f.get('hopo') == 'ho' for f in fx), 'pull-offs': sum(f.get('hopo') == 'po' for f in fx),
        'slides': sum(any(k in f for k in ('slide', 'out', 'in')) for f in fx), 'bends': sum('bend' in f for f in fx), 'notes in triplets or other groups': sum('tup' in c for b in bars for c in b['beats']), 'repeats': sum(bool(b.get('end')) for b in bars)}
    if any(count.values()): print('Signs read: ' + ', '.join(f'{v} {k}' for k, v in count.items() if v) + (f'; {len(played)} bars when played through' if len(played) != len(bars) else ''))
    if warn:
        print('Check these bars:')
        for i, w in warn: print(f'  bar {i}: ' + '; '.join(w))
    else: print('Nothing looked doubtful.')
    print(f'Saved {out}')
    broken = sum(any('adds up' in t for t in w) for _, w in warn)
    if broken > .15 * len(bars):
        print(f'\n! {broken} of {len(bars)} bars have the wrong rhythm. This tab uses signs tab2gp cannot read yet, so the .gp needs a lot of fixing by hand.')
        if pak: print('! No quickRS song was made, because its timing would be wrong.'); pak = None
    if pak:
        sys.path.insert(0, str(HERE)); sys.dont_write_bytecode = True
        import feedpak
        for k, song in enumerate(songs or [None]):
            try:
                print('quickRS:', *feedpak.write(pak, [copy.deepcopy(b) for b in played], tuning, tempo, title, artist, {order.index(k - 1) + 1: v for k, v in sec.items() if k - 1 in order}, o.track or ('Bass' if n < 6 else 'Rhythm'), song, o.audio, o.start, o.start_bar, None if o.click_only else o.tone or ('bass' if n < 6 else 'clean')), sep='\n  '); break
            except feedpak.PakError as e:
                if not auto: sys.exit(f'quickRS file not written: {e}')
                print(f'quickRS: tried {song.name}: {e}')


if __name__ == '__main__': main()
