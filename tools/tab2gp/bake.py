#!/usr/bin/python3
"""Draws the digits, rests and words the tab reader compares a page with, for crates/qrs-tabs/src/templates.bin.

quickRS reads tabs without any font of its own that way, so it reads them the same on every machine. Run this again only
to add a word or a typeface. Needs numpy, Pillow and the URW base 35 fonts:  python3 bake.py ../../crates/qrs-tabs/src/templates.bin
"""
import struct, sys, zlib
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
ROBOTO, MUSIC, URW = str(HERE / 'Roboto-Bold.ttf'), str(HERE / 'Bravura.otf'), '/usr/share/fonts/urw-base35/'
WORDS = ['full', '1/2', '1/4', '3/4', '1 1/2', '2', '1½', '½', '¼', '¾'] + [d for d in '13456789x'] + [f'x{n}' for n in range(2, 10)] + [f'{n}x' for n in range(2, 10)]
FACES = [ROBOTO] + [URW + f for f in ('C059-Bold.otf', 'C059-Italic.otf', 'C059-BdIta.otf', 'C059-Roman.otf', 'NimbusSans-Regular.otf', 'NimbusSans-Bold.otf', 'NimbusSans-Italic.otf', 'NimbusRoman-Italic.otf', 'NimbusRoman-BoldItalic.otf')]
out = bytearray()


def item(name, a, h, w):
    """name, size when drawn, and the picture."""
    n = name.encode(); out.extend(struct.pack('<B', len(n)) + n + struct.pack('<ffHH', h, w, *a.shape) + a.astype(np.uint8).tobytes())


def section(items):
    out.extend(struct.pack('<H', len(items)))
    for i in items: item(*i)


def frets(glyphs, half, sizes):
    r, W = [], 2 * half + 1
    for g in glyphs:
        for z in sizes:
            f = ImageFont.truetype(ROBOTO, round(z * 8)); b = f.getbbox(g); w, h = b[2] - b[0], b[3] - b[1]
            for px in range(0, 8, 2):
                for py in range(0, 8, 2):
                    im = Image.new('L', (W * 8, 15 * 8), 255); ImageDraw.Draw(im).text(((W * 8 - w) / 2 - b[0] + px - 4, (15 * 8 - h) / 2 - b[1] + py - 4), g, font=f, fill=0)
                    r.append((g, 255 - np.asarray(im.resize((W, 15), Image.BOX)), 15, W))
    return r


def cut(ch, font, size, canvas, at, to, how=None, anchor=None, limit=0):
    im = Image.new('L', canvas, 0); ImageDraw.Draw(im).text(at, ch, font=ImageFont.truetype(font, size), fill=255, anchor=anchor); m = np.asarray(im)
    if limit: r, c = np.flatnonzero(m.max(1) > limit), np.flatnonzero(m.max(0) > limit); m = m[r[0]:r[-1] + 1, c[0]:c[-1] + 1]
    else: x0, y0, x1, y1 = im.getbbox(); m = m[y0:y1, x0:x1]
    return np.asarray(Image.fromarray(m).resize(to, how or Image.BILINEAR)), m.shape[0], m.shape[1]


section(frets([str(d) for d in range(10)] + ['X'], 6, (14, 14.5, 15)))
section(frets([str(d) for d in range(10, 30)], 10, (14, 15)))
section([(k, a, h / 6, w / 6) for k, ch in (('1', '\ue4e5'), ('1/2', '\ue4e6'), ('1/4', '\ue4e7'), ('1/8', '\ue4e8')) for a, h, w in [cut(ch, MUSIC, 228, (400, 900), (100, 450), (12, 24), Image.BOX, 'ls')]])
section([(str(d), *q) for d in range(10) for q in (cut(str(d), URW + 'C059-Bold.otf', 60, (80, 90), (10, 5), (16, 24), limit=90), cut(chr(0xE080 + d), MUSIC, 100, (160, 240), (40, 120), (16, 24), anchor='ls', limit=90))])
section([(w, *cut(w, f, 60, (400, 120), (20, 20), (32, 16))) for w in WORDS for f in FACES] + [(w, *cut(chr(c + int(w)), MUSIC, 100, (400, 300), (100, 200), (32, 16), anchor='ls')) for w in WORDS if w.isdigit() for c in (0xE080, 0xE880)])
z = zlib.compress(bytes(out), 9); Path(sys.argv[1]).write_bytes(z); print(len(out), 'bytes,', len(z), 'packed')
