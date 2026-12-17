# Genera index.html (reel con estilo de la serie: marco 3D, karaoke amarillo, pegatinas, capitulos, cierre). V=v (1080x1920) o h (1920x1080) por ?v=
import json, re, html, subprocess, os
os.chdir(os.path.dirname(os.path.abspath(__file__)))
voice = [(0.2, "00-gancho"), (5.6, "01-crossfade"), (29.6, "02-mcp"), (50.9, "03-cues"), (62.1, "04-referencia"), (68.9, "05-anacrusa"), (78.1, "06-enfoque"), (84.5, "07-cierre")]
lines = {int(m.group(1)): m.group(2) for m in (re.match(r"(\d)\. (.*)", l) for l in open("guion-voz.md", encoding="utf8")) if m}
hot = {"crossfade", "asistente", "IA", "cues", "referencia", "anacrusa", "enfoque", "gratis", "deshacer", "solo", "lectura", "antes"}
WORDS = {k: v for k, v in json.load(open("vo/words.json", encoding="utf8")).items()}
def dur(n): return float(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", f"vo/{n}.mp3"]).strip())
caps = []
for i, (t0, name) in enumerate(voice):
    orig = lines[i].split()
    import difflib, unicodedata
    norm = lambda w: "".join(c for c in unicodedata.normalize("NFD", w.lower()) if c.isalnum() and not unicodedata.combining(c))
    ww = WORDS[name]
    sm = difflib.SequenceMatcher(None, [norm(w) for w in orig], [norm(w[0]) for w in ww], autojunk=False)
    tm = [None] * len(orig)
    for blk in sm.get_matching_blocks():
        for k in range(blk.size): tm[blk.a + k] = ww[blk.b + k][1]
    d = dur(name)
    known = [k for k, v in enumerate(tm) if v is not None]
    for k in range(len(orig)):
        if tm[k] is None:
            lo = max([x for x in known if x < k], default=None); hi = min([x for x in known if x > k], default=None)
            t_lo = tm[lo] if lo is not None else 0.0; t_hi = tm[hi] if hi is not None else d - 0.2
            i_lo = lo if lo is not None else -1; i_hi = hi if hi is not None else len(orig)
            tm[k] = t_lo + (t_hi - t_lo) * (k - i_lo) / (i_hi - i_lo)
    words, times = [], []
    k = 0
    while k < len(orig):
        w = orig[k]
        if norm(w) == "libretracks" and k + 2 < len(orig) and norm(orig[k + 1]) == "punto":
            words.append("libretracks.com"); times.append(t0 + tm[k] + 0.0); k += 3; continue
        if i == 0 and norm(w) == "novedades": break
        words.append(w); times.append(t0 + tm[k]); k += 1
    chunks, cur = [], []
    for w, tm in zip(words, times):
        cur.append((w, tm))
        if len(cur) >= 3 and (w[-1] in ".,:?!" or len(cur) >= 5): chunks.append(cur); cur = []
    if cur:
        if chunks and len(cur) < 3: chunks[-1] += cur
        else: chunks.append(cur)
    for k, ch in enumerate(chunks):
        a = ch[0][1] - 0.05; b = (chunks[k + 1][0][1] - 0.05) if k + 1 < len(chunks) else t0 + d + 0.2
        big = " big" if i == 0 else ""
        ws = "".join(f'<span class="cw{" hot" if w.strip("¿?,.:!") in hot else ""}" data-w="{tm:.2f}">{html.escape(w)}</span> ' for w, tm in ch)
        caps.append(f'<div class="cap{big}" data-a="{a:.2f}" data-b="{b:.2f}">{ws}</div>')
# escena: t0, t1, foco (x,y), zoom vertical, zoom horizontal, inclinacion
scenes = [(0, 5.4, 960, 540, 1.1, 1.0, -7), (5.4, 15.4, 960, 540, 1.15, 1.0, 8), (15.4, 29.4, 1000, 430, 1.5, 1.25, -8), (29.4, 37.9, 700, 420, 1.2, 1.0, 7),
          (37.9, 50.7, 1100, 540, 1.1, 1.0, -7), (50.7, 62.0, 650, 620, 1.3, 1.1, 8), (62.0, 68.8, 960, 330, 1.2, 1.0, -7),
          (68.8, 78.0, 960, 540, 1.1, 1.0, 7), (78.0, 84.3, 960, 540, 1.1, 1.0, -7)]
sc = "".join(f'<section class="scene" data-s="{a}" data-e="{b}" data-fx="{fx}" data-fy="{fy}" data-zv="{zv}" data-zh="{zh}" data-ry="{ry}"><div class="dev"><div class="band"><img class="fr"></div></div></section>\n' for a, b, fx, fy, zv, zh, ry in scenes)
stick = [("🔀 CROSSFADE ENTRE CANCIONES", 5.8, 29.4, -3), ("🤖 ASISTENTE DE IA", 29.8, 50.7, 3), ("🎹 BIBLIOTECA DE CUES", 51.1, 62.0, -3), ("🔒 MODO REFERENCIA", 62.4, 68.8, 3),
         ("🎤 ANACRUSA EN LA LETRA", 69.2, 78.0, -3), ("🎯 MODO ENFOQUE", 78.4, 84.3, 3)]
st = "".join(f'<div class="stk" data-a="{a}" data-b="{b}" data-r="{r}">{s}</div>' for s, a, b, r in stick)
chap = [("CROSSFADE", 5.4, 29.4), ("ASISTENTE IA", 29.4, 50.7), ("CUES", 50.7, 62.0), ("REFERENCIA", 62.0, 68.8), ("ANACRUSA", 68.8, 78.0), ("ENFOQUE", 78.0, 84.3)]
ch = "".join(f'<div class="c" data-a="{a}" data-b="{b}"><div class="bar"><i></i></div><span>{n}</span></div>' for n, a, b in chap)
tpl = open("index.tpl.html", encoding="utf8").read()
tpl = tpl.replace("%%SCENES%%", sc).replace("%%STK%%", st).replace("%%CAPS%%", "\n".join(caps)).replace("%%CHAP%%", ch)
open("index.html", "w", encoding="utf8").write(tpl); print("ok", len(caps))
