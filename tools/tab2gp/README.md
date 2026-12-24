tab2gp
------

Turns a printed guitar or bass tab (a PDF, PNG or JPG, such as an Ultimate
Guitar official tab printed to PDF) into a Guitar Pro `.gp` file and a quickRS
`.feedpak` song, with chord shapes over the tab. quickRS runs it from
*Settings > Library > Make songs from guitar tabs*; it also works on its own:

```
python3 tab2gp.py "my tab.pdf"
python3 tab2gp.py "my tab.pdf" --song "the same song.psarc"
python3 tab2gp.py --help
```

If the song folder has a song with the tab's title, the tab is lined up with it
and added as a part. Otherwise a synth guitar plays it over a click.

It needs Python 3 with numpy, Pillow and PyYAML, poppler-utils and ffmpeg. On
Fedora: `sudo dnf install python3-numpy python3-pillow python3-pyyaml poppler-utils ffmpeg-free`.

**What it reads:** frets, muted and ghost notes, rhythms, rests, ties, the tempo,
hammer-ons, pull-offs, slides, bends (quarter to two whole steps, releases and
pre-bends), triplets and groups of 5, 6 and 7, repeats and numbered endings.
Bars it isn't sure of are listed so you can check them.

**What has been tested:** notes, rhythms, rests and ties on two real Ultimate
Guitar tabs. The other signs only on tabs drawn by `test_marks.py`, because
neither tab has any; a real page may draw them differently.

**What it doesn't read:** vibrato, palm mutes, harmonics, jumps (D.S. al Coda),
lyrics and section names.

Chord names go by the shape, as if the guitar were in standard tuning when all
strings are tuned down alike. The fingering is a usual one, worked out from the
frets; the tab itself doesn't print it.

`python3 test_marks.py` runs the tests. No songs or tabs are included.

`Bravura.otf` and `Roboto-Bold.ttf` are under the SIL Open Font License
(`Bravura-OFL.txt`, `Roboto-OFL.txt`).
