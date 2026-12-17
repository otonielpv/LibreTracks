import json, glob, os
from faster_whisper import WhisperModel
m = WhisperModel("small", device="cpu", compute_type="int8")
out = {}
for f in sorted(glob.glob("vo/*.mp3")):
    segs, _ = m.transcribe(f, language="es", word_timestamps=True)
    out[os.path.basename(f)[:-4]] = [(w.word.strip(), round(w.start, 2), round(w.end, 2)) for s in segs for w in s.words]
    print(os.path.basename(f), len(out[os.path.basename(f)[:-4]]))
json.dump(out, open("vo/words.json", "w", encoding="utf8"), ensure_ascii=False)
