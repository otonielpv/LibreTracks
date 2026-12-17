# Montaje de las novedades: segmentos de vídeo (ffmpeg) + mezcla de voz, música, SFX y audio del crossfade.
import subprocess, os, json
os.chdir(os.path.dirname(os.path.abspath(__file__)))
MCP = r"D:\Videos\Tutoriales LibreTracks\2026-12-17 12-28-37.mp4"
FONT = "C\\:/Windows/Fonts/segoeuib.ttf"
YEL = "0xffd24a"; DARK = "0x0b0e13"

def tx(name, text):
    p = f"tx/{name}.txt"
    open(p, "w", encoding="utf8").write(text)
    return p

def tag(n, title, small=None):
    """Etiqueta 'NOVEDAD n' (caja amarilla) y titular blanco, arriba a la izquierda."""
    return "null"
    a = tx(f"tag{n}", f"NOVEDAD {n}")
    b = tx(f"title{n}", title)
    f = (f"drawtext=fontfile='{FONT}':textfile='{a}':fontsize=34:fontcolor={DARK}:box=1:boxcolor={YEL}:boxborderw=14:x=56:y=48:enable='gte(t,0.3)',"
         f"drawtext=fontfile='{FONT}':textfile='{b}':fontsize=62:fontcolor=white:box=1:boxcolor={DARK}@0.72:boxborderw=18:x=56:y=122:alpha='min(1,(t-0.4)*4)':enable='gte(t,0.4)'")
    if small:
        c = tx(f"cap{n}", small)
        f += f",drawtext=fontfile='{FONT}':textfile='{c}':fontsize=38:fontcolor=white:box=1:boxcolor={DARK}@0.72:boxborderw=16:x=(w-text_w)/2:y=h-120"
    return f

def run(args):
    r = subprocess.run(["ffmpeg", "-v", "error", "-y"] + args)
    if r.returncode: raise SystemExit("ffmpeg failed: " + " ".join(args[:6]))

NORM = "scale=1920:1080:force_original_aspect_ratio=increase,crop=1920:1080,fps=30,format=yuv420p"
segs = []
def seg(name, inputs, vf, dur):
    out = f"out/{name}.mp4"
    run(inputs + ["-vf", vf, "-t", f"{dur}", "-an", "-c:v", "libx264", "-preset", "fast", "-crf", "18", out])
    segs.append(out); print("seg", name, dur)

# S0 gancho
seg("s0", ["-ss", "8", "-i", "scenes/01-crossfade.mp4"], NORM, 5.4)
# S1a explicación del crossfade
seg("s1a", ["-i", "scenes/01-crossfade.mp4"], f"setpts=PTS/1.8,{NORM},{tag(1, 'Crossfade entre canciones')}", 10.0)
# S1b demo con audio real (la ventana se ve en la regla)
seg("s1b", ["-ss", "7", "-i", "scenes/02-ventana.mp4"], f"{NORM},{tag(1, 'Crossfade entre canciones', 'Santo por siempre  →  Como en el Cielo · solape de 16 s')}", 14.0)
# S2 asistente IA: ajustes (app) + la IA trabajando (grabación del usuario, sin barra de tareas ni saludo)
seg("s2a", ["-i", "scenes/08-mcp.mp4"], f"setpts=PTS/2.33,{NORM},{tag(2, 'Asistente de IA')}", 8.5)
seg("s2b", ["-ss", "31", "-i", MCP],
    f"crop=1920:1032:0:0,setpts=PTS/5,scale=1920:1032,pad=1920:1080:0:24:color={DARK},fps=30,format=yuv420p,{tag(2, 'Asistente de IA', 'Le pides lo que quieras, y lo hace con los comandos de la app')}", 12.8)
# S3 cues
seg("s3", ["-i", "scenes/04-cues.mp4"], f"setpts=PTS/1.93,{NORM},{tag(3, 'Biblioteca de cues')}", 11.3)
# S4 referencia
seg("s4", ["-i", "scenes/06-referencia.mp4"], f"setpts=PTS/1.18,{NORM},{tag(4, 'Modo referencia')}", 6.8)
# S5 anacrusa
seg("s5", ["-ss", "2.5", "-i", "scenes/07-anacrusa.mp4"], f"setpts=PTS/1.82,{NORM},{tag(5, 'Anacrusa en la letra')}", 9.2)
# S6 enfoque
seg("s6", ["-ss", "1", "-i", "scenes/05-enfoque.mp4"], f"setpts=PTS/2.0,{NORM},{tag(6, 'Modo enfoque')}", 6.3)
# S7 cierre
seg("s7", ["-f", "lavfi", "-i", f"color=c={DARK}:s=1920x1080:r=30"], "format=yuv420p", 7.6)

open("out/list.txt", "w").write("".join(f"file '{os.path.basename(s)}'\n" for s in segs))
run(["-f", "concat", "-safe", "0", "-i", "out/list.txt", "-c", "copy", "out/clean.mp4"])

# ---- audio ----
starts = {"s0": 0, "s1a": 5.4, "s1b": 15.4, "s2a": 29.4, "s2b": 37.9, "s3": 50.7, "s4": 62.0, "s5": 68.8, "s6": 78.0, "s7": 84.3}
voice = [("00-gancho", 0.2), ("01-crossfade", 5.6), ("02-mcp", 29.6), ("03-cues", 50.9), ("04-referencia", 62.1),
         ("05-anacrusa", 68.9), ("06-enfoque", 78.1), ("07-cierre", 84.5)]
DUR = 91.9
SF = "../reel-ig-promo/sfx/"
inputs = []; fc = []; idx = 1
def add(f, pre=""):
    global idx
    inputs.extend((pre.split() if pre else []) + ["-i", f]); idx += 1; return idx - 1
vlabels = []
for name, t in voice:
    i = add(f"vo/{name}.mp3"); ms = int(t * 1000)
    fc.append(f"[{i}:a]aresample=48000,aformat=channel_layouts=stereo,adelay={ms}|{ms}[v{i}]"); vlabels.append(f"[v{i}]")
fc.append(f"{''.join(vlabels)}amix=inputs={len(vlabels)}:normalize=0,asplit=2[vo][vok]")
# audio real del crossfade (render offline de la app) bajo el vídeo 02-ventana
d = add("audio/join-60s.wav", "-ss 20.2 -t 14")
fc.append(f"[{d}:a]aresample=48000,aformat=channel_layouts=stereo,volume=1.0,adelay=15400|15400,asplit=2[demo][demok]")
# música: dos copias encadenadas para llegar a la duración
m1 = add(SF + "music-55.mp3"); m2 = add(SF + "music-55.mp3")
fc.append(f"[{m1}:a][{m2}:a]acrossfade=d=3,aresample=48000,aformat=channel_layouts=stereo,atrim=0:{DUR},volume=0.30,afade=t=out:st={DUR-2.5}:d=2.5[mus]")
fc.append("[vok][demok]amix=inputs=2:normalize=0[key]")
fc.append("[mus][key]sidechaincompress=threshold=0.03:ratio=8:attack=15:release=400[musd]")
sx = []
def sfx(kind, t, vol):
    i = add(SF + kind + ".mp3"); ms = int(max(t, 0) * 1000)
    fc.append(f"[{i}:a]aresample=48000,aformat=channel_layouts=stereo,volume={vol},adelay={ms}|{ms}[x{i}]"); sx.append(f"[x{i}]")
for k, t in starts.items():
    if k != "s0": sfx("whoosh", t - 0.1, 0.5)
for k in ("s0", "s1a", "s2a", "s3", "s4", "s5", "s6"):
    sfx("pop", starts[k] + 0.45, 0.45)
sfx("tap", 37.9 + 0.4, 0.7); sfx("chime", 85.4, 0.7)
fc.append(f"[vo][demo][musd]{''.join(sx)}amix=inputs={3+len(sx)}:normalize=0:duration=longest,atrim=0:{DUR},loudnorm=I=-14:TP=-1.5:LRA=11[aout]")
cmd = ["ffmpeg", "-v", "error", "-y", "-i", "out/clean.mp4"] + inputs + ["-filter_complex", ";".join(fc),
       "-map", "[aout]", "-ar", "48000", "-t", str(DUR), "out/mezcla.wav"]
# el input 0 es el vídeo: los índices de add() empiezan en 1
subprocess.run(cmd, check=True); print("ok")
