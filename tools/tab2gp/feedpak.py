"""Write a quickRS .feedpak from the bars tab2gp has read."""
import json, os, shutil, subprocess, sys, tempfile, zipfile
from fractions import Fraction as F
from pathlib import Path

STD = {6: [40, 45, 50, 55, 59, 64], 4: [28, 33, 38, 43], 5: [23, 28, 33, 38, 43], 7: [35, 40, 45, 50, 55, 59, 64]}


class PakError(Exception): pass


def cli():
    c = os.environ.get('QRS_CLI') or shutil.which('quickrs-cli') or str(Path.home() / '.local/opt/quickRS/quickrs-cli')
    if not Path(c).exists(): raise PakError('quickrs-cli was not found, so an existing song cannot be read.')
    return c


def from_song(song, tmp):
    """Unpack an existing .psarc or .feedpak: (folder, manifest)."""
    import yaml
    d = Path(tmp) / 'song.feedpak'
    if song.is_dir(): shutil.copytree(song, d)
    elif song.suffix.lower() == '.psarc':
        r = subprocess.run([cli(), 'feedpak', str(song), '-o', str(d), '--dir'], capture_output=True, text=True)
        if r.returncode or not (d / 'manifest.yaml').exists(): raise PakError(f'quickRS could not read {song.name}: {(r.stderr or r.stdout).strip()}')
    else:
        with zipfile.ZipFile(song) as z: z.extractall(d)      # zipfile keeps members inside d
        if not (d / 'manifest.yaml').exists():
            inner = next(d.glob('*/manifest.yaml'), None)
            if not inner: raise PakError(f'{song.name} has no manifest.yaml')
            d = inner.parent
    return d, yaml.safe_load((d / 'manifest.yaml').read_text())


def grid(d, man):
    """(beat times, index of each bar's first beat) of an existing song."""
    t = json.loads((d / man['song_timeline']).read_text())['beats'] if man.get('song_timeline') else []
    if not t: raise PakError('that song has no beat map to line the tab up with')
    return [b['time'] for b in t], [i for i, b in enumerate(t) if b['measure'] > 0]


def chart_pitches(d, man):
    """(time, pitch class) of every note in the song's existing parts."""
    out = []
    for a in man.get('arrangements', []):
        tn = a.get('tuning') or [0] * 6; base = STD.get(len(tn), STD[6])
        if a.get('type') == 'bass' and len(tn) == 6: base = STD[4] + [47, 52]
        c = json.loads((d / a['file']).read_text())
        for n in c.get('notes', []) + [dict(m, t=ch['t']) for ch in c.get('chords', []) for m in ch.get('notes', [])]:
            if n['s'] < len(tn) and not n.get('mt') and not n.get('fhm'): out.append((n['t'], (base[n['s']] + tn[n['s']] + n['f'] + (a.get('capo') or 0)) % 12))
    return sorted(out)


def find_start(bars, tuning, times, downs, pitches):
    """The song bar (0-based) where tab bar 1 belongs: chords that fit the notes, bar lengths that agree."""
    tab = []
    for b in bars:
        pcs = {(tuning[len(tuning) - 1 - n[1]] + n[2]) % 12 for c in b['beats'] for n in c['notes'] if n[2] is not None}
        low = [min(((tuning[len(tuning) - 1 - n[1]] + n[2]) for n in c['notes'] if n[2] is not None), default=None) for c in b['beats']]
        tab.append((b['time'][0], pcs, {x % 12 for x in low if x is not None}))
    lens = [q - p for p, q in zip(downs, downs[1:] + [len(times)])]
    end = downs[1:] + [None]
    inbar = [{p for t, p in pitches if times[s] - .04 <= t < (times[e] if e is not None else 1e9) - .04} for s, e in zip(downs, end)]
    res = []
    for s in range(-2, len(downs)):
        fit = tot = bad = 0
        for i, (n, pcs, low) in enumerate(tab):
            j = i + s
            if not 0 <= j < len(downs): bad += 1; continue
            if j < len(downs) - 1 and lens[j] != n: bad += 1
            if pcs and inbar[j]: tot += 1; fit += len(low & inbar[j]) / max(1, len(low))
        if tot >= min(8, len(tab) / 2): res.append((fit / tot - bad / len(tab), s))
    res.sort(reverse=True)
    if not res: return None, 0, 0
    return res[0][1], res[0][0], res[0][0] - (res[1][0] if len(res) > 1 else 0)


def pad(v): return list(v) + [-1] * (6 - len(v))


def signs(n, fx, fret, st, nxt):
    """Hammer-ons, slides and bends the way quickRS's charts name them."""
    if fx.get('from'): n[fx['from']] = True
    if fx.get('slide') and nxt.get(st) is not None:
        n['sl'] = nxt[st]
        if fx['slide'] == 'legato': n['ln'] = True
    elif fx.get('out'): n['slu'] = min(24, fret + 5) if fx['out'] == 'up' else max(0, fret - 5)
    b = fx.get('bend')
    if b:
        L = n['sus']; v = b['to']; n['bn'] = v
        c = [(0, v if b['pre'] else 0)] + ([] if b['pre'] else [(L * (.25 if b.get('release') else .5), v)]) + ([(L * .5, v), (L, 0)] if b.get('release') else [(L, v)])
        n['bnv'] = [{'t': round(t, 3), 'v': x} for t, x in c]


def chart(bars, tuning, times, start_beat, name):
    """The part's JSON: every tab beat placed on the song's beat map."""
    ns = len(tuning)
    def at(x):
        x = float(x); i = max(0, min(int(x), len(times) - 2))
        return round(times[i] + (x - i) * (times[i + 1] - times[i]), 3)
    notes, chords, tpl, anchors, ids, ringing = [], [], [], [], {}, {}
    pos, shape, hands = F(start_beat), {}, []
    for bi, b in enumerate(bars):
        p = pos
        for ci, c in enumerate(b['beats']):
            nxt = next((x for x in b['beats'][ci + 1:] + [y for z in bars[bi + 1:bi + 2] for y in z['beats']] if x['notes']), None)
            nxt = {ns - 1 - m[1]: m[2] for m in nxt['notes']} if nxt else {}
            t = at(p); step = c['dur'] * b['time'][1] / 4; ns_ = []
            if c['tie']:                      # rings on: lengthen the notes that started it
                for _, s, *_ in c['notes']:
                    if ns - 1 - s in ringing: o, n = ringing[ns - 1 - s]; n['sus'] = round((at(p + step) - o) * .95, 3)
            elif t >= 0 and c['notes']:
                for _, s, fret, _, _, fx in sorted(c['notes'], key=lambda n: -n[1]):
                    st = ns - 1 - s; n = {'s': st, 'f': shape.get(st, 0) if fret is None else fret}
                    if fret is None: n['mt'] = n['fhm'] = True
                    elif c['dur'] > F(1, 2) or any(k in fx for k in ('slide', 'out', 'bend')): n['sus'] = round((at(p + step) - t) * .9, 3)
                    if fret is not None: signs(n, fx, fret, st, nxt)
                    ns_.append(n); ringing[st] = (t, n)
                new = {n['s']: n['f'] for n in ns_ if 'mt' not in n}
                if new and (len(new) >= len(shape) or any(shape.get(k) != v for k, v in new.items())): shape = {**new}
                if len(ns_) == 1: n = ns_[0]; n['t'] = t; notes.append(n)
                else:
                    fr = [next((n['f'] for n in ns_ if n['s'] == k), -1) for k in range(max(6, ns))]; h = c.get('shape') or {'name': '', 'fingers': []}
                    key = (h['name'], tuple(fr), tuple(h['fingers']))
                    if key not in ids: ids[key] = len(tpl); tpl.append({'name': h['name'], 'frets': fr, 'fingers': [g if f > 0 else -1 for f, g in zip(fr, pad(h['fingers']))]})
                    chords.append({'t': t, 'id': ids[key], 'notes': ns_})
                fr = [n['f'] for n in ns_ if n['f'] > 0]
                if fr:
                    a, w = min(fr), max(4, max(fr) - min(fr) + 1)
                    if not anchors or not (anchors[-1]['fret'] <= a and max(fr) < anchors[-1]['fret'] + anchors[-1]['width']):
                        anchors.append({'time': t, 'fret': a, 'width': w})
            h = c.get('shape')
            if h and p + step > 0:
                k = ('hand', h['name'], tuple(h['frets']))
                if k not in ids: ids[k] = len(tpl); tpl.append({'name': h['name'], 'frets': pad(h['frets']), 'fingers': pad(h['fingers'])})
                if h.get('start') or not hands or hands[-1]['chord_id'] != ids[k]: hands.append({'chord_id': ids[k], 'start_time': max(0, t)})
                hands[-1]['end_time'] = at(p + step)
            p += step
        pos += b['time'][0]
    offs = [a - b for a, b in zip(tuning, STD[ns])]
    return {'name': name, 'tuning': offs, 'capo': 0, 'notes': notes, 'chords': chords, 'anchors': anchors, 'handshapes': hands, 'templates': tpl}, offs


def seconds(f):
    r = subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'a:0', '-show_entries', 'format=duration:stream=codec_name', '-of', 'json', str(f)], capture_output=True, text=True)
    j = json.loads(r.stdout or '{}')
    if not j.get('streams'): raise PakError(f'{f} is not an audio file I can read')
    return float(j['format']['duration']), j['streams'][0]['codec_name']


def make_click(path, bars, tempo):
    """A metronome for the whole tab after a one-bar count-in, high click on beat 1. Returns where bar 1 begins."""
    import wave
    import numpy as np
    rate = 44100; t = np.arange(int(rate * .05)) / rate
    hi, lo = (g * np.sin(2 * np.pi * f * t) * np.exp(-t * 90) for f, g in ((1600, .8), (1000, .5)))
    lead = .5; at, hits = lead, []
    for b in bars[:1] + bars:
        for q in range(b['time'][0]): hits.append((at, q == 0)); at += 60 / tempo * 4 / b['time'][1]
    y = np.zeros(int((at + 1.5) * rate))
    for x, first in hits: i = round(x * rate); y[i:i + len(t)] += hi if first else lo
    with wave.open(str(path), 'wb') as w: w.setparams((1, 2, rate, 0, 'NONE', '')); w.writeframes((y * 32767).astype('<i2').tobytes())
    return lead + bars[0]['time'][0] * 60 / tempo * 4 / bars[0]['time'][1]


def pack(d, out):
    part = out.with_name(out.name + '.part')
    with zipfile.ZipFile(part, 'w') as z:
        for f in sorted(d.rglob('*')):
            if f.is_file(): z.write(f, f.relative_to(d), zipfile.ZIP_STORED if f.suffix in ('.ogg', '.png', '.jpg') else zipfile.ZIP_DEFLATED)
    part.replace(out)


def to_ogg(src, dst):
    r = subprocess.run(['ffmpeg', '-y', '-v', 'error', '-i', str(src), '-vn', '-map_metadata', '-1', '-c:a', 'libvorbis', '-q:a', '6', str(dst)], capture_output=True, text=True)
    if r.returncode: raise PakError('ffmpeg could not convert the audio: ' + r.stderr.strip())


def read_wav(p):
    import wave
    import numpy as np
    with wave.open(str(p)) as w: return np.frombuffer(w.readframes(w.getnframes()), '<i2').reshape(-1, w.getnchannels()).mean(1) / 32768, w.getframerate()


def pieces(c, end):
    """Stretches of under a minute (quickRS's limit), cut where the notes before have stopped."""
    ev = sorted([(n['t'], n['t'] + n.get('sus', 0)) for n in c['notes']] + [(h['t'], h['t'] + max(n.get('sus', 0) for n in h['notes'])) for h in c['chords']])
    out, a = [], ev[0][0]
    while True:
        inside = [e for e in ev if a <= e[0]]
        if not inside: return out
        a = inside[0][0]
        if ev[-1][0] < a + 57: return out + [(a, ev[-1][0] + .1)]
        # least ringing over the cut, then the latest cut
        cuts = [(max(0, max(e for s, e in ev if a <= s < t) - t - .05), -t) for t, _ in ev if a + 15 <= t <= a + 57] or [(0, -(a + 57))]
        b = -min(cuts)[1]; out.append((a, b)); a = b


def add_guitar(d, tmp, wav, c, pid, tone):
    """Mix quickRS's synth playing the part into the click track."""
    import wave
    import numpy as np
    from concurrent.futures import ThreadPoolExecutor
    pak = Path(tmp) / 'synth.feedpak'; pack(d, pak); click, rate = read_wav(wav); jobs = pieces(c, len(click) / rate)
    def one(k):
        a, b = jobs[k]; o = Path(tmp) / f'synth{k}.wav'
        r = subprocess.run([cli(), 'synth', str(pak), '--arr', pid, '--from', f'{a - .02:.3f}', '--to', f'{b - .02:.3f}', '--tone', tone, '-o', str(o)], capture_output=True, text=True)
        if r.returncode or not o.exists(): raise PakError('the synth guitar could not be made: ' + (r.stderr or r.stdout).strip())
        return o
    with ThreadPoolExecutor(2) as ex: files = list(ex.map(one, range(len(jobs))))
    y = None
    for (a, _), f in zip(jobs, files):
        g, sr = read_wav(f)
        if y is None: x = np.arange(int(len(click) * sr / rate)) / sr; y = np.interp(x, np.arange(len(click)) / rate, click) * .35
        i = round((a - .02) * sr); g = g[-i:] if i < 0 else g; i = max(0, i); g = g[:len(y) - i]; y[i:i + len(g)] += g * .7
    y *= min(1, .97 / np.abs(y).max())
    with wave.open(str(wav), 'wb') as w: w.setparams((1, 2, sr, 0, 'NONE', '')); w.writeframes((y * 32767).astype('<i2').tobytes())


def write(out, bars, tuning, tempo, title, artist, sections, name, song=None, audio=None, start=None, start_bar=None, tone=None):
    """Returns lines to print."""
    say = []; kind = 'bass' if len(tuning) < 6 else 'guitar'
    with tempfile.TemporaryDirectory() as tmp:
        if song:
            d, man = from_song(song, tmp); times, downs = grid(d, man)
            if start_bar is not None: s = start_bar - 1
            else:
                s, score, lead = find_start(bars, tuning, times, downs, chart_pitches(d, man))
                if s is None or score < .6 or lead < .05:
                    raise PakError('could not tell where the tab starts in that song. Give the song bar where tab bar 1 falls with --start-bar.')
                say.append(f'Lined up with {song.name}: tab bar 1 is song bar {s + 1} at {times[downs[s]] if s >= 0 else 0:.2f} s ({score:.0%} match)')
            sb = downs[s] if s >= 0 else downs[0] + sum(-bars[i]['time'][0] for i in range(-s))
            total = sum(b['time'][0] for b in bars)
            while len(times) < sb + total + 2: times.append(times[-1] + times[-1] - times[-2])
            title = man['title'] + f' ({kind} tab)'       # same title and length would be hidden behind the original
            man['title'] = title; man.pop('rocksmith', None)
            for a in man['arrangements']: a.pop('rocksmith', None)
        else:
            d = Path(tmp) / 'new'; (d / 'stems').mkdir(parents=True); click = audio is None
            if click: audio = Path(tmp) / 'click.wav'; start = make_click(audio, bars, tempo); title += f' ({kind} tab, click)'
            length, codec = seconds(audio)
            if codec == 'vorbis' and audio.suffix.lower() == '.ogg': shutil.copy(audio, d / 'stems/full.ogg')
            else:
                to_ogg(audio, d / 'stems/full.ogg')
            beat = [60 / tempo * 4 / b['time'][1] for b in bars for _ in range(b['time'][0])]
            times, tl, i = [start], [], 0
            for x in beat: times.append(times[-1] + x)
            for k, b in enumerate(bars):
                for q in range(b['time'][0]): tl.append({'time': round(times[i], 3), 'measure': -1 if q else k + 1}); i += 1
            sb = 0; secs = [{'name': v.lower(), 'number': 1, 'time': tl[sum(b['time'][0] for b in bars[:k - 1])]['time']} for k, v in sorted(sections.items()) if 1 <= k <= len(bars)]
            (d / 'song_timeline.json').write_text(json.dumps({'version': 1, 'beats': tl, 'sections': secs}))
            man = {'feedpak_version': '1.0.0', 'title': title, 'artist': artist, 'duration': round(length, 3), 'arrangements': [],
                   'stems': [{'id': 'full', 'file': 'stems/full.ogg', 'default': True}], 'song_timeline': 'song_timeline.json'}
            if times[-1] > length + 2: say.append(f'! the tab ends at {times[-1]:.0f} s but the audio is only {length:.0f} s long: check --tempo and --start')
            say.append(f'Click track at {tempo} bpm with a one-bar count-in.' if click else f'Steady {tempo} bpm from {start:g} s. If the notes drift from the recording, adjust --tempo and --start.')
        c, offs = chart(bars, tuning, times, sb, name)
        cents = next((a['centOffset'] for a in man['arrangements'] if a.get('centOffset')), 0)    # the recording's own pitch
        c['centOffset'] = cents
        pid = 'bass' if kind == 'bass' else 'rhythm'; used = {a['id'] for a in man['arrangements']}; n = 2
        while pid in used: pid = f'{pid.rstrip("0123456789")}{n}'; n += 1
        (d / 'arrangements').mkdir(exist_ok=True); (d / f'arrangements/{pid}.json').write_text(json.dumps(c))
        man['arrangements'].insert(0, {'id': pid, 'name': name, 'file': f'arrangements/{pid}.json', 'type': kind, 'tuning': offs, 'capo': 0, 'centOffset': cents})
        # JSON is valid YAML
        (d / 'manifest.yaml').write_text(json.dumps(man, indent=1, ensure_ascii=False))
        if not song and click and tone and (c['notes'] or c['chords']):
            try: add_guitar(d, tmp, audio, c, pid, tone); to_ogg(audio, d / 'stems/full.ogg'); say.append(f'A synth guitar ({tone}) plays the tab over a quiet click.')
            except PakError as e: say.append(f'! click only: {e}')
        pack(d, out)
    say.append(f'Parts: {", ".join(a["name"] for a in man["arrangements"])}; {len(c["chords"])} chords, {len(c["notes"])} single notes')
    say.append(f'Saved {out}  ("{title}")')
    return say
