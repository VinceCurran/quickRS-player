"""The signs between and around the notes: slides, hammer-ons, pull-offs, bends, tuplets and repeats.

Each sign is found by laying its shape over the picture: a sign counts only if ink follows the whole shape.
What does not fit is left alone, and tab2gp reports the bar as holding something unread.
"""
import copy
from fractions import Fraction as F
import numpy as np

SP = 14.4
TUPLETS = {3: 2, 5: 4, 6: 4, 7: 4}          # n notes in the time of m


def runs(v):
    d = np.diff(np.concatenate(([0], np.asarray(v).astype(int), [0])))
    return list(zip(np.flatnonzero(d == 1), np.flatnonzero(d == -1)))


class Page:
    """One staff's picture, asked 'is there ink along this path?'"""
    def __init__(self, ink, clean, yi, used):
        self.ink, self.clean, self.yi, self.used = ink, clean, yi, used
        self.free = np.where(used, 0, clean); self.erase = np.zeros_like(used); self.near = {}
        self.hidden = used.copy()
        for y in yi: self.hidden[y - 2:y + 3] = True

    def inked(self, level):
        """Where there is ink here or one pixel up or down."""
        if level not in self.near:
            f = self.free > level; g = f.copy(); g[1:] |= f[:-1]; g[:-1] |= f[1:]; self.near[level] = g
        return self.near[level]

    def along(self, xs, ys, level=70):
        """For each path (a row of xs, ys): the share that is inked, leaving out what the string lines and notes cover, and how much was looked at."""
        xi, yr = np.round(xs).astype(int), np.round(ys).astype(int); H, W = self.free.shape
        out = (xi < 0) | (xi >= W) | (yr < 1) | (yr >= H - 1); xi, yr = np.clip(xi, 0, W - 1), np.clip(yr, 0, H - 1)
        see = ~self.hidden[yr, xi]; v = self.inked(level)[yr, xi] & see; n = see.sum(-1)
        return np.where(out.any(-1), 0, v.sum(-1) / np.maximum(1, n)), n / xi.shape[-1]

    def thin(self, xs, ys, off=4):
        """A drawn line is thin: just above and below it the paper is mostly blank."""
        xi, yr = np.round(xs).astype(int), np.round(ys).astype(int); H, _ = self.free.shape
        return all((self.free[np.clip(yr + d, 0, H - 1), xi] > 90).mean() < .45 for d in (-off, off))

    def rub(self, xs, ys, r=3):
        for x, y in zip(np.round(xs).astype(int), np.round(ys).astype(int)): self.erase[max(0, y - r):y + r + 1, max(0, x - 1):x + 2] = True


def wide(c, t): return (18 if c['ghost'] else 0) or (11 if t[2] is not None and t[2] > 9 else 7)


LINES = np.array([(a, b, i, j) for a in (3, 4, 5, 6) for b in (3, 4, 5, 6) for i in (0, 2, 4, 6) for j in (0, 2, 4, 6)], float)
ARCS = np.array([(side, base, h, i, j) for side in (-1, 1) for base in (2, 4, 6, 8) for h in (2, 3, 4, 5, 6, 7, 8, 10, 12, 14) for i in (0, 3) for j in (0, 3)], float)


def find_line(pg, p, q, y, way):
    """A straight stroke from x=p to x=q across string y; way +1 climbs, -1 falls."""
    a, b, i, j = LINES[q - LINES[:, 3] - p - LINES[:, 2] >= 7].T[:, :, None]
    if not len(a): return None
    u = np.linspace(0, 1, 40); xs = p + i + (q - j - p - i) * u; ys = y + way * (a - (a + b) * u); v, seen = pg.along(xs, ys)
    s = np.where((v >= .9) & (seen > .3), v + (q - p - i - j)[:, 0] * .001, 0)
    for k in np.argsort(-s)[:6]:
        if s[k] > 0 and pg.thin(xs[k], ys[k], 5): return xs[k], ys[k]
    return None


def find_arc(pg, p, q, y):
    """A slur from x=p to x=q over (or under) string y."""
    side, base, h, i, j = ARCS[q - ARCS[:, 4] - p - ARCS[:, 3] >= 7].T[:, :, None]
    if not len(side): return None
    u = np.linspace(0, 1, 50); xs = p + i + (q - j - p - i) * u; ys = y + side * (base + h * 4 * u * (1 - u)); v, seen = pg.along(xs, ys, 45)
    s = np.where((v >= .88) & (seen >= .4), v + h[:, 0] * .001, 0)
    if not s.any(): return None
    mid = slice(12, 38); s = np.where(pg.along(xs[:, mid], ys[:, mid], 45)[0] >= .9, s, 0)
    # curved, not straight: nothing on the chord between its ends
    s = np.where((h[:, 0] >= 5) & (pg.along(xs[:, mid], np.repeat(ys[:, :1], 26, 1), 90)[0] > .5), 0, s); k = int(np.argmax(s))
    return (xs[k], ys[k], side[k, 0]) if s[k] > 0 else None


def slides_and_slurs(pg, cols):
    line = [c for c in cols if c['notes']]
    for i, c in enumerate(line):
        for t in c['notes']:
            y = pg.yi[t[1]]; fx = t[5]
            if t[2] is None: continue
            p = int(c['x']) + wide(c, t); path = [(c, t)]
            for d in line[i + 1:i + 7]:
                u = next((u for u in d['notes'] if u[1] == t[1]), None)
                if u is None or u[2] is None: break
                path.append((d, u)); q = int(d['x']) - wide(d, u)
                step = path[-2][1][2] - path[-1][1][2]
                if len(path) == 2 and u[2] != t[2] and q - p >= 7:
                    ln = find_line(pg, p, q, y, 1 if step < 0 else -1)
                    if ln: fx['slide'] = 'shift'; pg.rub(*ln)
                if fx.get('slur') or any(a[1][2] == b[1][2] for a, b in zip(path, path[1:])): break
                arc = find_arc(pg, p, q, y)
                if arc:
                    pg.rub(arc[0], arc[1]); m = int(arc[0].mean()); top = int(arc[1].min() if arc[2] < 0 else arc[1].max())
                    r = (top - 13, top) if arc[2] < 0 else (top, top + 13)
                    pg.erase[max(0, r[0]):r[1] + 1, m - 7:m + 8] = True            # an H, P or sl. written on the slur
                    for (_, a), (_, b) in zip(path, path[1:]):
                        a[5]['slur'] = True
                        if a[5].get('slide'): a[5]['slide'] = 'legato'
                        else: a[5]['hopo'] = 'ho' if b[2] > a[2] else 'po'; b[5]['from'] = a[5]['hopo']
                    break


def stubs(pg, cols):
    """Short strokes with no note at the other end: slides into and out of a note. Runs last, on ink nothing else has claimed."""
    line = [c for c in cols if c['notes']]
    for c in line:
        for t in c['notes']:
            if t[2] is None or c['tie']: continue
            y, w, fx = pg.yi[t[1]], wide(c, t), t[5]; x = int(c['x'])
            def stub(sign):
                for L in (16, 14, 12, 10, 8):
                    p, q = sorted((x + sign * w, x + sign * (w + L)))
                    if p < 6 or any(d is not c and p - 6 < d['x'] < q + 6 for d in cols): continue
                    for way in (1, -1):
                        ln = find_line(pg, p, q, y, way)
                        if not ln: continue
                        # it stands alone: a digit, a bracket or a curve has more ink around it
                        box = (pg.free[y - 11:y + 12, p - 4:q + 5] > 70) & ~pg.hidden[y - 11:y + 12, p - 4:q + 5]; on = np.zeros(pg.free.shape, bool); xi, yr = np.round(ln[0]).astype(int), np.round(ln[1]).astype(int)
                        for d in (-2, -1, 0, 1, 2): on[yr + d, xi] = True; on[yr + d, xi - 1] = True; on[yr + d, xi + 1] = True
                        if (box & ~on[y - 11:y + 12, p - 4:q + 5]).sum() > 3: continue
                        pg.rub(*ln); return way
            if not any(k in fx for k in ('slide', 'slur')):
                s = stub(1)
                if s: fx['out'] = 'up' if s > 0 else 'down'
            if not pg.erase[y - 6:y + 7, max(0, x - w - 6):x - w].any():
                s = stub(-1)
                if s: fx['in'] = 'below' if s > 0 else 'above'


def heads(pg, up=True):
    """Filled arrowheads: [(x, y of the tip, y of the base)]."""
    ink = pg.free > 110; top = pg.yi[0]; out = []
    lim = (max(0, top - 50), pg.yi[-1])
    seen = np.zeros(ink.shape[1], bool)
    # rows widening from a tip of 1-3 px to a base of 5-10 px within 4-11 rows
    for y in range(lim[0] + 12, lim[1]):
        for s, e in runs(ink[y]):
            if not 5 <= e - s <= 11: continue
            m = (s + e - 1) / 2; k = -1 if up else 1; ws, yy = [e - s], y + k
            while 0 <= yy < ink.shape[0] and len(ws) < 14:
                r = [q for q in runs(ink[yy, s - 1:e + 1]) if q[1] - q[0] >= 1]
                if len(r) != 1 or r[0][1] - r[0][0] > ws[-1] or abs(s - 1 + (r[0][0] + r[0][1] - 1) / 2 - m) > 1.6: break
                ws.append(r[0][1] - r[0][0]); yy += k
            back = ink[y - k, max(0, s):e].sum() if 0 <= y - k < ink.shape[0] else 0
            blank = not ink[yy, s:e].any() if 0 <= yy < ink.shape[0] else True
            if 4 <= len(ws) <= 12 and ws[-1] <= 3 and ws[0] - ws[-1] >= 3 and back <= 4 and blank and len(set(ws)) >= 3: out.append((m, yy - k, y))
    keep = []
    for h in sorted(out, key=lambda h: -abs(h[2] - h[1])):
        if all(abs(h[0] - k[0]) > 5 or abs(h[1] - k[1]) > 6 for k in keep): keep.append(h)
    return sorted(keep)


def shaft(pg, x, base):
    """Whether a line runs down from an arrowhead, so that it is not part of a letter or a number."""
    x = int(round(x)); return bool((pg.free[base + 1:base + 13, max(0, x - 2):x + 3].max(1) > 90).mean() > .8 and (pg.free[base + 3:base + 13, max(0, x - 6):x + 7] > 90).sum(1).max() <= 5)


def bow(x0, y0, x1, y1, bend):
    """Curve from (x0, y0) that leaves sideways and arrives upright; bend 0 is a straight line."""
    u = np.linspace(0, 1, 60); cx, cy = (x0 + x1) / 2 + bend * (x1 - x0) / 2, (y0 + y1) / 2 + bend * (y0 - y1) / 2
    return (1 - u) ** 2 * x0 + 2 * u * (1 - u) * cx + u * u * x1, (1 - u) ** 2 * y0 + 2 * u * (1 - u) * cy + u * u * y1


def follow(pg, x0, y0, x1, y1):
    c = [bow(x0 + dx, y0 + dy, x1, y1, b) for dx in (-2, 0, 2, 4) for dy in (-4, -2, 0, 2) for b in (0, .3, .5, .7, .85, 1)]
    xs, ys = np.array([q[0] for q in c]), np.array([q[1] for q in c]); v, seen = pg.along(xs, ys); v = np.where(seen > .3, v, 0); k = int(np.argmax(v))
    return (v[k], xs[k], ys[k]) if v[k] >= .88 else None


def up_and_over(pg, line, x, base, done):
    """A bend and its release drawn as one line, where the tip of the bend's own arrow is hidden: from a note up to a peak and down to the arrowhead at x."""
    best = None
    for c in line:
        if not 16 < x - c['x'] < 100: continue
        for t in c['notes']:
            if t[2] is None or id(t) in done: continue
            y = pg.yi[t[1]]
            for by in range(max(2, pg.yi[0] - 50), min(base, y) - 7, 3):
                for bx in range(int(c['x']) + 8, int(x) - 6, 2):
                    if pg.free[by:by + 8, bx - 1:bx + 2].max() < 90: continue
                    g = follow(pg, c['x'] + wide(c, t), y, bx, by + 6)
                    if not g: continue
                    f = follow(pg, bx + 2, by + 2, x, base - 1)
                    if f and (best is None or f[0] + g[0] > best[0]): best = (f[0] + g[0], (c, t, bx, by, f, g))
    return best and best[1]


def bends(pg, cols, amount):
    """amount(box) reads the text over an arrow in half steps, or None."""
    line = [c for c in cols if c['notes']]; lost = []; tops = []
    for x, tip, base in heads(pg):
        best = None
        for c in line:
            if not -4 <= x - c['x'] <= 60: continue
            for t in c['notes']:
                if t[2] is None: continue
                y = pg.yi[t[1]]
                if base > y - 5: continue
                if abs(x - c['x']) <= 3: v = pg.along(np.full(40, x), np.linspace(y - 9, base + 2, 40)); f = (v[0],) if v[1] > .2 and v[0] >= .9 else None; kind = 'pre'
                else: f = follow(pg, c['x'] + wide(c, t), y, x, base + 1); kind = 'up'
                if f and (best is None or (f[0], -abs(x - c['x'])) > best[0]): best = ((f[0], -abs(x - c['x'])), c, t, kind, f)
        if not best:
            if tip < pg.yi[0] - 4 and shaft(pg, x, base): lost.append(x)
            continue
        _, c, t, kind, f = best; half = amount(x, tip)
        t[5]['bend'] = {'to': half or 2, 'pre': kind == 'pre'}
        if half is None: c['warn'].append('bend whose size could not be read, taken as a full bend')
        if kind == 'up': pg.rub(f[1], f[2])
        else: pg.erase[int(tip):pg.yi[t[1]], int(x) - 4:int(x) + 5] = True
        pg.erase[max(0, int(tip) - 1):base + 2, int(x) - 6:int(x) + 7] = True; tops.append((x, tip, c, t))
    for x, tip, base in heads(pg, up=False):
        for bx, by, c, t in sorted(tops, key=lambda b: -b[0]):
            if not 3 < x - bx < 90: continue
            # leaves the top sideways, comes down upright
            f = next((f for y0 in (by, by + 3, by + 6, by + 9) if (f := follow(pg, bx + 2, y0, x, base - 1))), None)
            if f: break
        else:
            f = up_and_over(pg, line, x, base, {id(q[3]) for q in tops})
            if not f: continue
            c, t, bx, by, f, g = f; half = amount(bx, by); t[5]['bend'] = {'to': half or 2, 'pre': False}
            if half is None: c['warn'].append('bend whose size could not be read, taken as a full bend')
            pg.rub(g[1], g[2]); pg.erase[max(0, int(by) - 1):int(by) + 11, int(bx) - 6:int(bx) + 7] = True
        t[5]['bend']['release'] = True; pg.rub(f[1], f[2]); pg.erase[base - 1:int(tip) + 2, int(x) - 6:int(x) + 7] = True
    return lost


def tuplet_numbers(pg, digit):
    """Small lone 3s, 5s, 6s and 7s above the staff or under the beams: [(x, number)]."""
    out = []; top, bot = pg.yi[0], pg.yi[-1]
    for a, b in ((max(0, top - 46), top - 3), (bot + 36, min(pg.ink.shape[0], bot + 66))):
        z = pg.ink[a:b] > 110
        for s, e in runs(z.any(0)):
            if e - s > 13:                          # inside a bracket: look at what stands taller than its line
                rows = [(p, q) for p, q in runs(z[:, s:e].any(1))]
                sub = [(s + p, s + q) for p, q in runs(z[:, s:e].sum(0) >= 4)]
            else: sub = [(s, e)]
            for p, q in sub:
                if not 3 <= q - p <= 12: continue
                near = z[:, max(0, p - 7):q + 7].copy(); near[:, min(p, 7):min(p, 7) + q - p] = False
                r = [(u, v) for u, v in runs(z[:, p:q].any(1)) if v - u >= 6]
                if len(r) != 1: continue
                u, v = r[0]
                if v - u > 15 or near[u:v].sum() > 8: continue
                n = digit((a + u, a + v, p, q))
                if n in TUPLETS: out.append(((p + q - 1) / 2, n))
    return out


def apply_tuplets(bar, want):
    """If the bar is too long, squeeze the groups that have a number, each found by where its number stands."""
    beats = bar['beats']; tot = sum(c['dur'] for c in beats)
    if tot <= want or not bar.get('tup'): return 0
    picks = []
    for x, n in bar['tup']:
        best = None
        for i in range(len(beats)):
            for j in range(i + 1, min(len(beats), i + n) + 1):
                g = beats[i:j]; u = sum(c['dur'] for c in g) / n
                if j - i < 2 or u not in (F(1, 8), F(1, 4), F(1, 2), F(1), F(2)) or not all((c['dur'] / u * 2).denominator == 1 for c in g): continue
                off = abs((g[0]['x'] + g[-1]['x']) / 2 - x)
                if off <= max(7, .12 * (g[-1]['x'] - g[0]['x'])) and (best is None or off < best[0]): best = (off, i, j, n)
        if best: picks.append(best)
    taken = set(); done = []
    for off, i, j, n in sorted(picks):
        if taken & set(range(i, j)): continue
        taken |= set(range(i, j)); done.append((i, j, n))
    new = tot - sum(sum(c['dur'] for c in beats[i:j]) * (1 - F(TUPLETS[n], n)) for i, j, n in done)
    if new != want: return 0                        # the numbers do not explain the bar: change nothing
    for i, j, n in done:
        for c in beats[i:j]: c['base'] = c['dur']; c['tup'] = (n, TUPLETS[n]); c['dur'] = c['dur'] * F(TUPLETS[n], n)
    return len(done)


def repeat_dots(pg, s, e):
    """(dots left of the bar line, dots right of it)."""
    n = len(pg.yi); mid = (pg.yi[0] + pg.yi[-1]) / 2; z = pg.ink > 110
    def side(a, b):
        if a < 0 or b > z.shape[1]: return False
        for off in (SP, SP / 2):
            boxes = []
            for y in (mid - off, mid + off):
                y = int(round(y)); w = z[y - 5:y + 6, a:b]; r = [q for q in runs(w.any(0)) if q[1] - q[0] >= 2]
                if len(r) != 1 or not 3 <= r[0][1] - r[0][0] <= 7: break
                k = runs(w[:, r[0][0]:r[0][1]].any(1)); k = [q for q in k if q[1] - q[0] >= 3]
                if len(k) != 1 or not 3 <= k[0][1] - k[0][0] <= 7 or w[k[0][0]:k[0][1], r[0][0]:r[0][1]].mean() < .55: break
                boxes.append((a + r[0][0], a + r[0][1], y))
            if len(boxes) == 2 and abs(boxes[0][0] - boxes[1][0]) <= 1:
                for p, q, y in boxes: pg.erase[y - 6:y + 7, p - 1:q + 1] = True
                return True
        return False
    return side(s - 12, s - 1), side(e + 1, e + 12)


def endings(pg, edges, digit):
    """Brackets over the bars: [(first x, last x, {numbers} or None)]."""
    out = []; top = pg.yi[0]; a = max(0, top - 50); z = pg.ink[a:top - 4] > 100
    for y in range(z.shape[0]):
        for s, e in runs(z[y]):
            if e - s < 45 or not any(abs(s - x) <= 7 for x in edges) or any(abs(s - o[0]) < 8 for o in out): continue
            hook = z[y:y + 12, max(0, s - 1):s + 3].any(1)
            if len(hook) < 7 or hook.mean() < .8: continue
            nums = []; zone = z[y + 3:y + 22, s + 4:s + 44]
            for p, q in runs(zone.any(0)):
                r = np.flatnonzero(zone[:, p:q].any(1))
                if q - p >= 3 and r[-1] - r[0] >= 6:
                    n = digit((a + y + 3 + r[0], a + y + 4 + r[-1], s + 4 + p, s + 4 + q))
                    if n: nums.append(n)
            out.append((s, e, set(nums) or None))
    return out


def play_order(bars):
    """Indexes of the bars in the order they are played."""
    out, i, start, turn = [], 0, 0, 1
    while i < len(bars) and len(out) < 5000:
        b = bars[i]
        if b.get('start') and i != start: start, turn = i, 1
        if b.get('alt') and turn not in b['alt']:
            i += 1; continue
        out.append(i)
        if b.get('end'):
            most = b['end']
            if b.get('alt'):
                j = i; most = max(b['alt'])
                while j < len(bars) and bars[j].get('alt'): most = max(most, *bars[j]['alt']); j += 1
            if turn < most: turn += 1; i = start; continue
            last = i + 1 >= len(bars) or not bars[i + 1].get('alt')
            if last: start, turn = i + 1, 1
        elif b.get('alt') and (i + 1 >= len(bars) or not bars[i + 1].get('alt')): start, turn = i + 1, 1
        i += 1
    return out


def unroll(bars): return [copy.deepcopy(bars[i]) for i in play_order(bars)]
