#!/usr/bin/env node
/**
 * YouTube chapters for a release video, from the composed scenes and the cuts
 * tighten.mjs made:
 *
 *   node scripts/tutorial-video/tighten.mjs <in.mp4> <out.tight.mp4> | tee marketing/video-<NEW>/tighten.log
 *   node scripts/youtube/chapters.mjs scripts/tutorial-video/novedades-<NEW>.es.json marketing/video-<NEW>
 *
 * Scene lengths come from <videoDir>/compose/<id>.mp4 (what compose.mjs laid
 * end to end); the cuts from <videoDir>/tighten.log. Each scene's title is
 * its "chapter" field in the script, or its id. YouTube wants the first one at
 * 0:00, at least three, and each at least 10 s long, so a shorter one is
 * merged with the next (the last one with the one before).
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

const [scriptPath, videoDir] = process.argv.slice(2);
if (!scriptPath || !videoDir) {
  console.error("usage: chapters.mjs <novedades-<NEW>.es.json> <marketing/video-<NEW>>");
  process.exit(1);
}

const script = JSON.parse(readFileSync(scriptPath, "utf8"));
const logPath = path.join(videoDir, "tighten.log");
const cuts = existsSync(logPath)
  ? [...readFileSync(logPath, "utf8").matchAll(/cut ([\d.]+) → ([\d.]+)/g)].map((m) => [Number(m[1]), Number(m[2])])
  : [];
if (!cuts.length) console.error(`[chapters] no cuts in ${logPath}: timestamps are for the untightened video`);

const probe = (file) =>
  Number(execFileSync("ffprobe", ["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", file], { encoding: "utf8" }).trim());
const removedBefore = (t) => cuts.reduce((sum, [a, b]) => sum + (a < t ? Math.min(b, t) - a : 0), 0);

let clock = 0;
const raw = [];
for (const scene of script.scenes) {
  const file = path.join(videoDir, "compose", `${scene.id}.mp4`);
  if (!existsSync(file)) throw new Error(`missing ${file}: run compose.mjs first`);
  raw.push({ title: scene.chapter ?? scene.id, start: clock - removedBefore(clock) });
  clock += probe(file);
}
const end = clock - removedBefore(clock);

const chapters = [];
for (let i = 0; i < raw.length; i++) {
  const next = raw[i + 1]?.start ?? end;
  const pending = chapters.at(-1);
  if (pending?.short) {
    pending.title += ` · ${raw[i].title}`;
    pending.short = next - pending.start < 10;
  } else {
    chapters.push({ ...raw[i], short: next - raw[i].start < 10 });
  }
}
if (chapters.length > 1 && chapters.at(-1).short) {
  const last = chapters.pop();
  chapters.at(-1).title += ` · ${last.title}`;
}

const stamp = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
for (const c of chapters) console.log(`${stamp(c.start)} ${c.title}`);
