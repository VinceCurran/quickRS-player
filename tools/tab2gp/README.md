tab2gp
------

The first version of quickRS's guitar tab reader, in Python. **quickRS doesn't use
it any more:** the reader is now built in (`crates/qrs-tabs`), and
`quickrs-cli from-tab` runs it from a terminal. This stays for two jobs:

* `bake.py` draws the digits, rests and letters the built-in reader compares a
  page with, into `crates/qrs-tabs/src/templates.bin`.
* `test_marks.py --save DIR` draws small tabs with known contents; some of them
  are the built-in reader's tests (`crates/qrs-tabs/tests/drawn`).

It also still works on its own, and can put a tab on any audio file:

```
python3 tab2gp.py "my tab.pdf" --audio song.mp3 --start 12.5
python3 tab2gp.py --help
```

It needs Python 3 with numpy, Pillow and PyYAML, poppler-utils and ffmpeg. On
Fedora: `sudo dnf install python3-numpy python3-pillow python3-pyyaml poppler-utils ffmpeg-free`.

**What it reads:** frets, muted and ghost notes, rhythms, rests, ties, the tempo,
hammer-ons, pull-offs, slides, bends (quarter to two whole steps, releases and
pre-bends), triplets and groups of 5, 6 and 7, repeats and numbered endings.
Bars it isn't sure of are listed so you can check them.

**What has been tested:** notes, rhythms, rests and ties on three real Ultimate
Guitar tabs. The other signs only on tabs drawn by `test_marks.py`, because
none of the three has any; a real page may draw them differently.

**What it doesn't read:** vibrato, palm mutes, harmonics, jumps (D.S. al Coda),
lyrics and section names.

Chord names go by the shape, as if the guitar were in standard tuning when all
strings are tuned down alike. The fingering is a usual one, worked out from the
frets; the tab itself doesn't print it.

`python3 test_marks.py` runs the tests. No songs or tabs are included.

`Bravura.otf` and `Roboto-Bold.ttf` are under the SIL Open Font License
(`Bravura-OFL.txt`, `Roboto-OFL.txt`).
