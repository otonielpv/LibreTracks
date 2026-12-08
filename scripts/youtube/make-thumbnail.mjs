#!/usr/bin/env node
/**
 * YouTube thumbnail for a release video: 1280x720 PNG (YouTube's size, well
 * under its 2 MB limit), captured with the local Chrome/Edge in headless mode,
 * like scripts/poster/make-poster.mjs.
 *
 *   node scripts/youtube/make-thumbnail.mjs --spec marketing/video-1.19.0/youtube/thumbnail.json
 *
 * Spec (paths relative to the spec file):
 *   {
 *     "version": "1.19.0",
 *     "kicker": "NOVEDADES",
 *     "headline": "Tempo y tono\na mitad de canción",
 *     "chips": ["Medleys", "Rejilla", "FLAC y MP3"],
 *     "shot": "shot.png",          // a frame of the video, 1920x1080
 *     "focus": [0.62, 0.45],        // optional: point of the shot to keep in view (0..1)
 *     "accent": "#2fe0b0",          // optional
 *     "out": "miniatura-1.19.0"     // optional
 *   }
 *
 * A thumbnail is read at the size of a stamp: 3-6 words of headline, huge,
 * high contrast, one picture. The chips repeat the other headline features.
 * The HTML is kept next to the PNG to fix a bad frame in a browser.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..", "..");
const FONTS = path.join(REPO, "apps", "desktop", "public", "fonts");

const CHROME = [
  process.env.LT_POSTER_CHROME,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
].filter(Boolean).find((p) => existsSync(p));

const arg = (name) => {
  const i = process.argv.indexOf(`--${name}`);
  if (i >= 0) return process.argv[i + 1];
  return process.argv.find((a) => a.startsWith(`--${name}=`))?.split("=")[1];
};

const specPath = arg("spec");
if (!specPath) {
  console.error("usage: make-thumbnail.mjs --spec <thumbnail.json>");
  process.exit(1);
}
if (!CHROME) {
  console.error("No Chrome/Edge found. Set LT_POSTER_CHROME to its path.");
  process.exit(1);
}

const spec = JSON.parse(readFileSync(specPath, "utf8"));
const dir = path.dirname(path.resolve(specPath));
const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const data = (file, mime) => `data:${mime};base64,${readFileSync(file).toString("base64")}`;
const font = (family, weight, file) =>
  `@font-face{font-family:'${family}';font-weight:${weight};src:url(${data(path.join(FONTS, file), "font/woff2")}) format('woff2');}`;

const accent = spec.accent ?? "#2fe0b0";
const [fx, fy] = spec.focus ?? [0.5, 0.5];
const shot = data(path.join(dir, spec.shot), "image/png");
const icon = data(path.join(REPO, "apps", "desktop", "src-tauri", "icons", "128x128@2x.png"), "image/png");
const headline = esc(spec.headline).replace(/\n/g, "<br>");
const chips = (spec.chips ?? []).map((c) => `<span class="chip">${esc(c)}</span>`).join("");

const html = `<!doctype html><html><head><meta charset="utf-8"><style>
${font("Space Grotesk", 700, "space-grotesk-700-latin.woff2")}
${font("Space Grotesk", 700, "space-grotesk-700-latin-ext.woff2")}
${font("Inter", 800, "inter-800-latin.woff2")}
${font("Inter", 800, "inter-800-latin-ext.woff2")}
*{margin:0;box-sizing:border-box}
html,body{width:1280px;height:720px;overflow:hidden;background:#07090c}
.shot{position:absolute;right:-40px;top:70px;width:900px;height:560px;border-radius:18px;overflow:hidden;
  transform:perspective(1600px) rotateY(-14deg) rotateZ(1.5deg);
  box-shadow:0 30px 80px #000c, 0 0 0 3px ${accent}66;
  background:url(${shot}) ${fx * 100}% ${fy * 100}% / 165% auto no-repeat}
.fade{position:absolute;inset:0;background:linear-gradient(90deg,#07090c 0%,#07090cf2 36%,#07090c88 56%,transparent 78%)}
.glow{position:absolute;left:-120px;top:-160px;width:760px;height:620px;background:radial-gradient(closest-side,${accent}33,transparent)}
.brand{position:absolute;left:56px;top:46px;display:flex;align-items:center;gap:14px;
  font:700 30px 'Space Grotesk';color:#fff;letter-spacing:.5px}
.brand img{width:52px;height:52px;border-radius:12px}
.version{position:absolute;right:48px;top:40px;font:800 44px Inter;color:#07090c;background:${accent};
  padding:6px 22px;border-radius:14px;box-shadow:0 8px 30px #0008}
.kicker{position:absolute;left:58px;top:168px;font:800 30px Inter;letter-spacing:6px;color:${accent}}
.headline{position:absolute;left:52px;top:214px;width:720px;font:700 92px/1.0 'Space Grotesk';color:#fff;
  text-shadow:0 6px 24px #000c;letter-spacing:-1px}
.chips{position:absolute;left:56px;bottom:56px;display:flex;gap:14px}
.chip{font:800 30px Inter;color:#fff;background:#ffffff1a;border:2px solid ${accent}aa;padding:10px 20px;border-radius:999px}
</style></head><body>
<div class="shot"></div><div class="fade"></div><div class="glow"></div>
<div class="brand"><img src="${icon}">LibreTracks</div>
<div class="version">${esc(spec.version)}</div>
<div class="kicker">${esc(spec.kicker ?? "NOVEDADES")}</div>
<div class="headline">${headline}</div>
<div class="chips">${chips}</div>
</body></html>`;

const base = spec.out ?? `miniatura-${spec.version}`;
const htmlPath = path.join(dir, `${base}.html`);
const pngPath = path.join(dir, `${base}.png`);
writeFileSync(htmlPath, html, "utf8");
rmSync(pngPath, { force: true });
execFileSync(CHROME, [
  "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
  "--window-size=1280,720", `--screenshot=${pngPath}`, `file:///${htmlPath.replace(/\\/g, "/")}`,
], { stdio: "inherit" });
console.log(pngPath);
