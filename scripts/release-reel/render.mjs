// Renderiza index.html fotograma a fotograma y lo pasa a ffmpeg.
// Uso: node render.mjs [salida.mp4] [fps] [segundos]   |   node render.mjs --frames 8.1,12.64
import { createRequire } from 'module';
import { spawn } from 'child_process';
import path from 'path';
import { fileURLToPath, pathToFileURL } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('C:/Repos/LibreTracks/brag-output/work/node_modules/playwright-core');
const here = path.dirname(fileURLToPath(import.meta.url));
const url = pathToFileURL(path.join(here, 'index.html')).href;

const browser = await chromium.launch({ executablePath: 'C:/Program Files/Google/Chrome/Application/chrome.exe' });
const page = await browser.newPage({ viewport: { width: process.env.V==='h'?1920:1080, height: process.env.V==='h'?1080:1920 }, deviceScaleFactor: 1 });
await page.goto(url + '?t=0&v=' + (process.env.V||'v'));
await page.evaluate(() => window.ready);

if (process.argv[2] === '--frames') {
  for (const t of process.argv[3].split(',').map(Number)) {
    await page.evaluate(t => window.seek(t), t);
    await page.screenshot({ path: path.join(here, 'out', `f-${t.toFixed(2)}.jpg`), type: 'jpeg', quality: 85 });
  }
  await browser.close();
  process.exit(0);
}

const out = process.argv[2] || path.join(here, 'out', 'video-mudo.mp4');
const fps = +(process.argv[3] || 30), dur = +(process.argv[4] || 35);
const ff = spawn('ffmpeg', ['-v', 'error', '-y', '-f', 'image2pipe', '-framerate', String(fps), '-c:v', 'mjpeg', '-i', '-',
  '-c:v', 'libx264', '-preset', 'medium', '-crf', '18', '-pix_fmt', 'yuv420p', out], { stdio: ['pipe', 'inherit', 'inherit'] });
const n = Math.round(fps * dur);
for (let i = 0; i < n; i++) {
  await page.evaluate(t => window.seek(t), i / fps);
  const buf = await page.screenshot({ type: 'jpeg', quality: 95 });
  if (!ff.stdin.write(buf)) await new Promise(r => ff.stdin.once('drain', r));
  if (i % 150 === 0) console.log(`frame ${i}/${n}`);
}
ff.stdin.end();
await new Promise(r => ff.on('close', r));
await browser.close();
console.log('ok', out);
