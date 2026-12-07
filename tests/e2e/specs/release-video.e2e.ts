import { browser, $ } from "@wdio/globals";
import { cpSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import AppPage from "../pageobjects/app.page.js";
import { rectOf, runInPage } from "../utils/annotate.js";
import { parkOsCursor } from "../utils/osCursor.js";
import { Recorder, type VideoOptions } from "../utils/record.js";
import { L } from "../utils/uiText.js";

/**
 * Not a test — records the DESKTOP scenes of the release video
 * (docs/RELEASE_PROCESS.md step 11a). Rewritten every release for that
 * release's features; git history keeps the previous ones. This one is
 * 1.19.0: tempo and key tracks, the click/grid tempo, medleys, the Grid menu,
 * clip trim handles, FLAC/MP3 render, collect files, custom voice guide
 * announcements, Ableton import and Portuguese, the click headroom.
 *
 *   LT_RELEASEVIDEO=1 LT_TUTORIAL_DIR=marketing/video-1.19.0 LT_SHOTS_SESSION=<COPY of a real session>  *     npx wdio run tests/e2e/wdio.conf.ts --spec tests/e2e/specs/release-video.e2e.ts --mochaOpts.timeout 2400000
 *
 * Session: «TestLetras2». It is copied first, so the tempo and key tracks and
 * the key change the video adds never reach the real one. The Grid menu goes
 * back to the value it had. Scenes with sound record the app's audio through
 * scripts/tutorial-video/loopback.py.
 *
 * Optional LT_TUTORIAL_SCENES=02-pistas,07-recorte re-encodes only those
 * scenes (the rest still run, so the app reaches the right state).
 */

const repoRoot = path.resolve(__dirname, "..", "..", "..");
const tutorialDir = path.resolve(process.env.LT_TUTORIAL_DIR ?? "marketing/video-1.19.0");
const golden = process.env.LT_SHOTS_SESSION ?? "";
const workDir = path.join(os.tmpdir(), "lt-release-video-session");
const session = golden ? path.join(workDir, path.basename(golden)) : "";
const only = (process.env.LT_TUTORIAL_SCENES ?? "").split(",").filter(Boolean);
const loopback = path.join(repoRoot, "scripts", "tutorial-video", "loopback.py");
const TITLES = {
  intro: ["Novedades de LibreTracks 1.19.0", "Tempo y tono en la canción, medleys, rejilla, FLAC y MP3, recopilar archivos"],
  end: ["LibreTracks 1.19.0", "Gratis en libretracks.com"],
  fixes: "Y además",
};
/** The «and also» card: improvements and fixes, shown, not narrated one by one. */
const FIXES = [
  "«Analizar canción» ya no cierra la app en ordenadores antiguos ni en macOS 12",
  "Un driver ASIO que se cuelga ya no cierra la app al abrir Configuración",
  "Los pads cambian de pack al instante y avisan si una nota no carga",
  "Timeline mucho más fluido en tablets Android de gama media",
  "«Borrar audio sin usar…» libera espacio en Configuración › Almacenamiento",
  "El control de transposición sigue el tono que suena",
  "Vuelven a abrir las sesiones que no cargaban tras partir un clip en su borde",
  "El invitado de una sesión de red ve las salidas, la voz guía y los pads del anfitrión",
  "En iPhone el explorador de Archivos respeta la orientación",
];

const tour = (id: string) => `[data-lt-tour="${id}"]`;
const W = 1920;
const H = 1080;
let video: VideoOptions;
let viewportW = W;
let viewportH = H;
let durations: Record<string, number> = {};
let scenesDir = "";

async function cdp<T = unknown>(cmd: string, params: Record<string, unknown> = {}): Promise<T> {
  const o = browser.options as { hostname?: string; port?: number };
  const url = `http://${o.hostname ?? "127.0.0.1"}:${o.port ?? 4444}/session/${browser.sessionId}/ms/cdp/execute`;
  const res = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ cmd, params }),
  });
  const body = (await res.json()) as { value: T };
  if (!res.ok) throw new Error(`cdp ${cmd}: ${JSON.stringify(body)}`);
  return body.value;
}

/** data-guide=<name> on the first visible match whose text contains `text` (or equals it). */
async function tagByText(selector: string, text: string, name: string, exact = false) {
  const ok = await runInPage(
    (sel: string, needle: string, tagName: string, isExact: boolean) => {
      document.querySelectorAll(`[data-guide="${tagName}"]`).forEach((el) => el.removeAttribute("data-guide"));
      const el = Array.from(document.querySelectorAll(sel)).find((e) => {
        const r = e.getBoundingClientRect();
        const label = (e.textContent ?? "").replace(/[▸›]/g, "").trim().toLowerCase();
        return r.width > 0 && r.height > 0 && (isExact ? label === needle.toLowerCase() : label.includes(needle.toLowerCase()));
      });
      if (!el) return false;
      el.setAttribute("data-guide", tagName);
      return true;
    },
    selector,
    text,
    name,
    exact,
  );
  if (!ok) throw new Error(`tagByText: ${selector} "${text}" not visible`);
  return `[data-guide="${name}"]`;
}

async function invoke<T = unknown>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  return (await browser.executeAsync(
    (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
      const w = window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> } };
      w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
    },
    cmd,
    args,
  )) as T;
}

async function setTimelineView(view: { cameraX?: number; zoomLevel?: number }) {
  await runInPage(
    (v: { cameraX?: number; zoomLevel?: number }) =>
      (window as unknown as { __ltE2E: { setTimelineView: (x: unknown) => void } }).__ltE2E.setTimelineView(v),
    view,
  );
  await browser.pause(800);
}

/**
 * A 16:9 page that fits INSIDE the real window. On a single 1080p monitor the
 * window cannot be 1080 tall (title bar, taskbar), and an emulated viewport
 * larger than the window gets scaled to fit, which puts every WebDriver click
 * a few pixels off; one past the screen edge is lost. Frames are still
 * encoded at 1920x1080 (see VideoOptions).
 */
async function emulate169(): Promise<{ w: number; h: number }> {
  const avail = await runInPage(() => ({ w: window.screen.availWidth, h: window.screen.availHeight }));
  await browser.setWindowRect(0, 0, Math.min(1940, avail.w), Math.min(1140, avail.h));
  await browser.pause(800);
  const real = await runInPage(() => ({ w: window.innerWidth, h: window.innerHeight }));
  const h = Math.min(H, real.h, Math.floor((real.w * 9) / 16));
  const w = Math.round((h * 16) / 9);
  await cdp("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 2, mobile: false });
  await browser.pause(1500);
  console.log(`[release-video] viewport ${w}x${h} (window ${real.w}x${real.h})`);
  return { w, h };
}

function scene(id: string) {
  const rec = new Recorder(
    cdp,
    id,
    { x: 0, y: 0, w: viewportW, h: viewportH },
    scenesDir,
    { x: viewportW * 0.62, y: viewportH * 0.7 },
    video,
  );
  const record = only.length === 0 || only.includes(id);
  const narration = durations[id] ?? 0;
  console.log(`[release-video] scene ${id}`);
  return {
    rec,
    /** Pads to the narration (plus a breath) and writes the clip. */
    async done() {
      await rec.holdUntil(narration + 0.7);
      if (record) await rec.encode();
    },
  };
}

/** Big centred title over the app. */
async function titleCard(text: string, sub: string) {
  await runInPage(
    (t: string, s: string) => {
      const el = document.createElement("div");
      el.id = "lt-tutorial-title";
      el.style.cssText =
        "position:fixed;inset:0;z-index:2147483646;display:flex;flex-direction:column;align-items:center;" +
        "justify-content:center;background:rgba(8,10,12,.82);font-family:Inter,Segoe UI,sans-serif;color:#fff";
      el.innerHTML =
        `<div style="font-size:64px;font-weight:800;letter-spacing:-1px">${t}</div>` +
        `<div style="margin-top:18px;font-size:28px;color:#57f1db">${s}</div>`;
      document.body.appendChild(el);
    },
    text,
    sub,
  );
}

/** A title over a list (the release's fixes). */
async function listCard(title: string, items: string[]) {
  await runInPage(
    (t: string, list: string[]) => {
      const el = document.createElement("div");
      el.id = "lt-tutorial-title";
      el.style.cssText =
        "position:fixed;inset:0;z-index:2147483646;display:flex;flex-direction:column;align-items:center;" +
        "justify-content:center;background:rgba(8,10,12,.9);font-family:Inter,Segoe UI,sans-serif;color:#fff";
      const rows = list
        .map(
          (item) =>
            `<li style="margin:10px 0;padding-left:34px;position:relative">` +
            `<span style="position:absolute;left:0;color:#57f1db">✓</span>${item}</li>`,
        )
        .join("");
      el.innerHTML =
        `<div style="font-size:52px;font-weight:800;letter-spacing:-1px;margin-bottom:28px">${t}</div>` +
        `<ul style="list-style:none;margin:0;padding:0;font-size:26px;max-width:1300px">${rows}</ul>`;
      document.body.appendChild(el);
    },
    title,
    items,
  );
}

async function removeTitleCard() {
  await runInPage(() => document.getElementById("lt-tutorial-title")?.remove());
}

/** Double click at a point, drawn by the recorder's cursor. */
async function doubleClickAt(rec: Recorder, at: { x: number; y: number }) {
  await rec.moveTo(at, 600);
  await browser
    .action("pointer", { id: "rv-mouse", parameters: { pointerType: "mouse" } })
    .move({ x: Math.round(at.x), y: Math.round(at.y) })
    .down()
    .up()
    .pause(80)
    .down()
    .up()
    .perform();
  await rec.hold(0.6);
}

/** The first visible element whose text contains `text`, among `selector`, clicked by the recorder. */
async function clickText(rec: Recorder, selector: string, text: string, settleMs = 900, exact = false) {
  await rec.click(await tagByText(selector, text, "rv-click", exact), settleMs);
}

describe("release video (desktop scenes)", function () {
  before(async function () {
    if (process.env.LT_RELEASEVIDEO !== "1") this.skip();
    if (!golden) throw new Error("LT_SHOTS_SESSION is required");
    durations = JSON.parse(readFileSync(path.join(tutorialDir, "narration", "durations.json"), "utf8"));
    scenesDir = path.join(tutorialDir, "scenes");
    mkdirSync(scenesDir, { recursive: true });
    rmSync(workDir, { recursive: true, force: true });
    cpSync(path.dirname(golden), workDir, { recursive: true });
    await AppPage.waitUntilBooted();
    await AppPage.reopenSessionUntil(session, (s) => s.tracks.length >= 5, 180_000);
    await AppPage.resetShell();
    await browser.pause(4000);
    await runInPage(() => {
      const notice = document.querySelector(".lt-video-setup-notice");
      const buttons = notice ? Array.from(notice.querySelectorAll("button")) : [];
      (buttons[buttons.length - 1] as HTMLButtonElement | undefined)?.click();
    });
    await browser.pause(500);
    const vp = await emulate169();
    viewportW = vp.w;
    viewportH = vp.h;
    video = { width: W, height: H, dpr: 2, viewport: vp };
  });

  beforeEach(() => parkOsCursor());

  afterEach(async function () {
    if (this.currentTest?.state === "failed") {
      try {
        await browser.saveScreenshot(path.join(tutorialDir, "FAILED.png"));
      } catch {
        /* the session may be gone */
      }
    }
  });

  it("records the scenes", async function () {
    const regions = async () =>
      [...((await AppPage.songView())?.regions ?? [])].sort((a, b) => a.startSeconds - b.startSeconds);
    const firstSong = async () => {
      const song = (await regions())[0];
      if (!song) throw new Error("the session has no songs");
      return song;
    };
    const fitSong = async () => {
      const song = await firstSong();
      const zoom = 1500 / ((song.endSeconds - song.startSeconds) * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, song.startSeconds * zoom * 18 - 120) });
    };
    const songBand = async () => {
      const song = await firstSong();
      const box = await rectOf(`.lt-region-hotspot[data-region-id="${song.id}"]`);
      if (!box) throw new Error("no song band");
      return box;
    };
    /** x on the page of a song time, through the song's band. */
    const xAt = async (seconds: number) => {
      const song = await firstSong();
      const band = await songBand();
      return band.x + ((seconds - song.startSeconds) / (song.endSeconds - song.startSeconds)) * band.w;
    };
    const rightClickSong = async (rec: Recorder) => {
      const band = await songBand();
      await rec.rightClick({ x: Math.max(band.x, 0) + 260, y: band.y + band.h / 2 });
      await rec.hold(0.8);
    };
    const plainHeader = ".lt-track-header:not(.is-tempo):not(.is-pitch):not(.is-folder):not(.is-automation)";
    const fileMenu = `${tour("topbar-file-menu")} .lt-top-menu-trigger`;
    const menuItem = ".lt-context-menu button";

    await fitSong();

    // 01 — title over the timeline.
    {
      const { rec, done } = scene("01-intro");
      await titleCard(TITLES.intro[0], TITLES.intro[1]);
      await rec.hold(Math.max(3, durations["01-intro"] - 2.2));
      await removeTitleCard();
      await rec.hold(1.5);
      await done();
    }

    // 02 — right-click a track › «Añadir pista de tempo», then the key track.
    {
      const { rec, done } = scene("02-pistas");
      for (const label of ["Añadir pista de tempo", "Añadir pista de tono"]) {
        const header = await rectOf(plainHeader);
        if (!header) throw new Error("02: no track header");
        await rec.rightClick({ x: header.x + header.w * 0.4, y: header.y + header.h / 2 });
        await rec.hold(0.8);
        const item = await tagByText(menuItem, L(label), "rv-add-lane").catch(() => "");
        if (item) {
          await rec.moveTo(item, 600);
          await rec.hold(0.6);
          await rec.click(item, 1200);
        } else {
          console.log(`[release-video] 02: no «${label}» (already there?)`);
          await rec.key("Escape", 400);
        }
      }
      if (await rectOf(".lt-track-header.is-tempo")) {
        await rec.zoomTo(".lt-track-header.is-tempo", { margin: 140, maxZoom: 1.5 });
        await rec.hold(1.5);
        await rec.zoomOut(400);
      }
      await done();
    }

    // 03 — double-click the key lane mid-song › +2, then play across it.
    let keyChangeAt = 0;
    {
      const { rec, done } = scene("03-tono");
      const song = await firstSong();
      keyChangeAt = song.startSeconds + (song.endSeconds - song.startSeconds) * 0.35;
      const pitchHeader = await rectOf(".lt-track-header.is-pitch");
      if (!pitchHeader) throw new Error("03: no key track");
      const x = await xAt(keyChangeAt);
      // The lane's overlay beside the key header: a double click inserts a
      // change at the height it lands on (+12 at the top, -12 at the bottom).
      const lane = await runInPage((headerY: number, headerH: number) => {
        const mid = headerY + headerH / 2;
        const el = Array.from(document.querySelectorAll(".lt-tempo-lane-overlay")).find((e) => {
          const r = e.getBoundingClientRect();
          return r.height > 0 && mid >= r.top && mid <= r.bottom;
        });
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { y: r.top, h: r.height };
      }, pitchHeader.y, pitchHeader.h);
      const top = (lane?.y ?? pitchHeader.y) + 12;
      const bottom = (lane?.y ?? pitchHeader.y) + (lane?.h ?? pitchHeader.h) - 12;
      const yPlusTwo = bottom - ((2 + 12) / 24) * (bottom - top);
      await rec.zoomTo({ x: x - 450, y: pitchHeader.y - 160, w: 900, h: pitchHeader.h + 320 }, { margin: 0, maxZoom: 1.6 });
      await doubleClickAt(rec, { x, y: yPlusTwo });
      if (await rectOf("#lt-dialog-input")) {
        await browser.keys(["Control", "a"]);
        await browser.keys(["Control"]);
        await rec.type("2");
        await rec.hold(0.8);
        await rec.key("Enter", 900);
      } else if (await rectOf(".lt-context-menu")) {
        await rec.hold(1);
        const plusTwo = await runInPage(() => {
          document.querySelectorAll('[data-guide="rv-plus2"]').forEach((el) => el.removeAttribute("data-guide"));
          const b = Array.from(document.querySelectorAll<HTMLButtonElement>(".lt-context-menu button")).find((el) =>
            /^\+2\b/.test((el.textContent ?? "").trim()),
          );
          b?.setAttribute("data-guide", "rv-plus2");
          return Boolean(b);
        });
        if (plusTwo) await rec.click('[data-guide="rv-plus2"]', 900);
        else await rec.key("Escape", 400);
      }
      await rec.hold(1.2);
      await rec.zoomOut(400);
      await invoke("seek_transport", { positionSeconds: Math.max(song.startSeconds, keyChangeAt - 5) });
      await browser.pause(500);
      await invoke("play_transport");
      await rec.realtimeWithAudio(10000, loopback);
      await invoke("stop_transport");
      await done();
    }

    // 04 — the ruler's menu: «Tempo del clic y la rejilla desde aquí…».
    {
      const { rec, done } = scene("04-clic");
      const ruler = await rectOf(tour("timeline-ruler"));
      if (!ruler) throw new Error("04: no ruler");
      await rec.rightClick({ x: ruler.x + ruler.w * 0.55, y: ruler.y + 30 });
      await rec.hold(0.8);
      const item = await tagByText(menuItem, L("Tempo del clic y la rejilla desde aquí"), "rv-click-tempo").catch(() => "");
      if (item) {
        await rec.zoomTo(".lt-context-menu", { margin: 60, maxZoom: 1.6 });
        await rec.moveTo(item, 700);
        await rec.hold(3);
        await rec.zoomOut(400);
      } else {
        console.log("[release-video] 04: no click/grid tempo item");
      }
      await rec.key("Escape", 600);
      await AppPage.resetShell();
      await done();
    }

    // 05 — right-click the song › «Crear medley…», the wizard, then close it.
    {
      const { rec, done } = scene("05-medley");
      await rightClickSong(rec);
      await clickText(rec, menuItem, L("Crear medley"), 1500);
      if (await rectOf(".lt-medley-modal")) {
        await rec.zoomTo(".lt-medley-modal", { margin: 30, maxZoom: 1.4 });
        await rec.hold(2.5);
        const bodyScroll = await runInPage(() => {
          const body = document.querySelector(".lt-medley-modal .lt-settings-modal-body") as HTMLElement | null;
          body?.scrollBy({ top: 320, behavior: "smooth" });
          return Boolean(body);
        });
        if (bodyScroll) for (let i = 0; i < 20; i++) await rec.frame(1 / 15);
        await rec.hold(3);
        await rec.zoomOut(400);
        const close = ".lt-medley-modal .lt-settings-modal-close";
        if (await rectOf(close)) await rec.click(close, 800);
        else await rec.key("Escape", 800);
      } else {
        console.log("[release-video] 05: no medley wizard");
      }
      await AppPage.resetShell();
      await done();
    }

    // 06 — the Grid menu: fixed 1 bar, triplets, then back to what it was.
    {
      const { rec, done } = scene("06-rejilla");
      const gridButton = ".lt-grid-menu > button";
      await rec.click(gridButton, 900);
      const panel = ".lt-grid-menu-panel";
      if (await rectOf(panel)) {
        const before = await runInPage(() => {
          const active = document.querySelector(".lt-grid-menu-panel button.is-active, .lt-grid-menu-panel button[aria-pressed='true']");
          return (active?.textContent ?? "").trim();
        });
        await rec.zoomTo(panel, { margin: 60, maxZoom: 1.6 });
        await rec.hold(1);
        await clickText(rec, `${panel} button`, L("1 compás"), 900, true);
        await clickText(rec, `${panel} button`, L("Tresillos"), 1200, true);
        await clickText(rec, `${panel} button`, L("Tresillos"), 700, true);
        if (before) await clickText(rec, `${panel} button`, before, 1000, true);
        await rec.zoomOut(400);
        if (await rectOf(panel)) await rec.click(gridButton, 600);
      } else {
        console.log("[release-video] 06: the grid menu did not open");
      }
      await AppPage.resetShell();
      await done();
    }

    // 07 — select a clip and drag its left handle; undone afterwards.
    {
      const { rec, done } = scene("07-recorte");
      const song = await firstSong();
      const zoom = 1500 / (40 * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, song.startSeconds * zoom * 18 - 200) });
      const view = await AppPage.songView();
      // Scroll the track list down past the tempo, key, guide and click rows.
      // The wheel over the headers did not move it: scroll its container in
      // steps until an audio track (not tempo/key/guide/click) is on screen.
      for (let step = 0; step < 12; step++) {
        const found = (await runInPage(() => {
          const isAudio = (e: Element) => {
            const r = e.getBoundingClientRect();
            const name = (e.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim();
            return r.height > 30 && r.top > 160 && r.bottom < window.innerHeight - 60 && name !== "" && !/guide|gu[ií]a|click|clic|tempo|tono|key/i.test(name);
          };
          const headers = Array.from(document.querySelectorAll(".lt-track-header"));
          if (headers.some(isAudio)) return true;
          let box: HTMLElement | null = headers[0]?.parentElement ?? null;
          while (box && !(box.scrollHeight > box.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(box).overflowY))) box = box.parentElement;
          if (box) box.scrollTop += 120;
          return false;
        })) as boolean;
        await browser.pause(300);
        if (found) break;
      }
      await browser.pause(400);
      // A long clip on a track whose header is on screen (the list is virtualised).
      const visible = (await runInPage(() =>
        Array.from(document.querySelectorAll(".lt-track-header"))
          .filter((e) => {
            const r = e.getBoundingClientRect();
            return r.height > 30 && r.top > 120 && r.bottom < window.innerHeight - 40;
          })
          .map((e) => (e.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim()),
      )) as string[];
      const clip = (view?.clips ?? [])
        .filter((c) => c.timelineStartSeconds >= song.startSeconds - 0.5 && c.timelineStartSeconds < song.endSeconds)
        .sort((a, b) => b.durationSeconds - a.durationSeconds)
        .find((c) => view?.tracks.some((t) => t.id === c.trackId && visible.includes(t.name) && !/^guide/i.test(t.name)));
      if (!clip) throw new Error(`07: no clip to trim (visible: ${visible.join(", ")})`);
      // The lanes line up with the track headers: the header gives the row.
      const trackName = view?.tracks.find((t) => t.id === clip.trackId)?.name ?? "";
      const row = await runInPage((name: string) => {
        const el = Array.from(document.querySelectorAll(".lt-track-header")).find(
          (e) => (e.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim() === name && e.getBoundingClientRect().height > 0,
        );
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { y: r.top, h: r.height };
      }, trackName);
      if (!row) throw new Error(`07: no header for ${trackName}`);
      const left = await xAt(clip.timelineStartSeconds);
      const mid = { x: left + 320, y: row.y + row.h / 2 };
      await rec.zoomTo({ x: left - 60, y: row.y - 120, w: 900, h: row.h + 240 }, { margin: 0, maxZoom: 1.8 });
      await rec.clickAt(mid, 900);
      await rec.hold(1);
      const edge = { x: left + 2, y: row.y + row.h / 2 };
      await rec.dragToCdp({ x: left + 180, y: edge.y }, 1400, { from: edge });
      await rec.hold(2);
      await rec.zoomOut(500);
      await browser.keys(["Control", "z"]);
      await browser.keys(["Control"]);
      await browser.pause(600);
      await done();
    }

    // 08 — right-click the song › «Renderizar audio…», the format list.
    {
      const { rec, done } = scene("08-render");
      await fitSong();
      await rightClickSong(rec);
      await clickText(rec, menuItem, L("Renderizar audio…"), 1500);
      const modal = '[aria-labelledby="lt-render-modal-title"]';
      if (await rectOf(modal)) {
        const formatSelect = await runInPage((sel: string) => {
          document.querySelectorAll('[data-guide="rv-format"]').forEach((el) => el.removeAttribute("data-guide"));
          const select = Array.from(document.querySelectorAll<HTMLSelectElement>(`${sel} select`)).find((s) =>
            Array.from(s.options).some((o) => o.value === "mp3"),
          );
          select?.setAttribute("data-guide", "rv-format");
          select?.scrollIntoView({ block: "center" });
          return Boolean(select);
        }, modal);
        if (formatSelect) {
          const format = '[data-guide="rv-format"]';
          await rec.zoomTo(format, { margin: 220, maxZoom: 1.6 });
          await rec.moveTo(format, 700);
          const select = await $(format);
          for (const index of [1, 2]) {
            await select.selectByIndex(index);
            await rec.hold(1.6);
          }
          await rec.hold(1);
          await select.selectByIndex(0);
          await rec.hold(0.8);
          await rec.zoomOut(400);
        } else {
          console.log("[release-video] 08: no format select");
        }
        await clickText(rec, `${modal} button`, L("Cancelar"), 800, true);
      } else {
        console.log("[release-video] 08: no render dialog");
      }
      await AppPage.resetShell();
      await done();
    }

    // 09 — File › Herramientas › «Recopilar archivos en la sesión…» (paths blurred).
    {
      const { rec, done } = scene("09-recopilar");
      await rec.click(fileMenu, 700);
      const tools = await tagByText(".lt-top-menu-dropdown button", L("Herramientas"), "rv-tools").catch(() => "");
      if (tools) {
        await rec.moveTo(tools, 600);
        await rec.hold(0.6);
      }
      await clickText(rec, ".lt-top-menu-dropdown button", L("Recopilar archivos en la sesión"), 2500);
      const collect = '[aria-labelledby="lt-collect-files-title"]';
      if (await rectOf(collect)) {
        await runInPage((sel: string) => {
          document.querySelectorAll<HTMLElement>(`${sel} li, ${sel} code, ${sel} .lt-path`).forEach((el) => {
            el.style.filter = "blur(5px)";
          });
        }, collect);
        await rec.zoomTo(collect, { margin: 30, maxZoom: 1.4 });
        await rec.hold(6);
        await rec.zoomOut(400);
        const cancel = await tagByText(`${collect} button`, L("Cancelar"), "rv-collect-cancel", true).catch(() => "");
        if (cancel) await rec.click(cancel, 800);
        else await rec.key("Escape", 800);
      } else {
        console.log("[release-video] 09: no collect dialog");
      }
      await AppPage.resetShell();
      await done();
    }

    // 10 — the voice guide panel's announcements, then «Crear Marca» › custom.
    {
      const { rec, done } = scene("10-anuncios");
      await rec.click(`${tour("topbar-voice-guide")} .lt-split-caret`, 1000);
      const cues = ".lt-voice-guide-custom-cues";
      if (await rectOf(cues)) {
        await runInPage((sel: string) => document.querySelector(sel)?.scrollIntoView({ block: "center" }), cues);
        await rec.zoomTo(cues, { margin: 120, maxZoom: 1.6 });
        await rec.moveTo(`${cues} .lt-pads-manage-btn`, 700);
        await rec.hold(2.2);
        await rec.zoomOut(400);
      } else {
        console.log("[release-video] 10: no custom cues block");
      }
      await rec.key("Escape", 600);
      await AppPage.resetShell();
      const ruler = await rectOf(tour("timeline-ruler"));
      if (!ruler) throw new Error("10: no ruler");
      await rec.rightClick({ x: ruler.x + ruler.w * 0.35, y: ruler.y + 30 });
      await rec.hold(0.6);
      await clickText(rec, menuItem, L("Crear Marca"), 900);
      const custom = await tagByText(menuItem, L("Anuncios personalizados"), "rv-custom-cues").catch(() => "");
      if (custom) {
        await rec.zoomTo(".lt-context-menu", { margin: 80, maxZoom: 1.6 });
        await rec.moveTo(custom, 700);
        await rec.hold(2.5);
        await rec.zoomOut(400);
      } else {
        console.log("[release-video] 10: no custom announcements group");
      }
      await rec.key("Escape", 400);
      await rec.key("Escape", 400);
      await AppPage.resetShell();
      await done();
    }

    // 11 — File › «Importar Reaper/Ableton», then Settings › General › Idioma.
    {
      const { rec, done } = scene("11-proyectos");
      await rec.click(fileMenu, 700);
      const importItem = await tagByText(".lt-top-menu-dropdown button", L("Importar Reaper/Ableton"), "rv-import").catch(() => "");
      if (importItem) {
        await rec.zoomTo(".lt-top-menu-dropdown", { margin: 80, maxZoom: 1.5 });
        await rec.moveTo(importItem, 700);
        await rec.hold(3);
        await rec.zoomOut(400);
      }
      await rec.key("Escape", 600);
      await AppPage.resetShell();
      await AppPage.openSettings();
      await runInPage(() => {
        const group = document.querySelector<HTMLElement>("#lt-settings-group-general");
        if (group && group.getAttribute("aria-expanded") !== "true") group.click();
      });
      await browser.pause(400);
      await runInPage(() => {
        document.querySelector<HTMLElement>("#lt-settings-tab-general")?.click();
      });
      await browser.pause(1200);
      const language = await runInPage(() => {
        document.querySelectorAll('[data-guide="rv-language"]').forEach((el) => el.removeAttribute("data-guide"));
        const select = Array.from(document.querySelectorAll<HTMLSelectElement>("select")).find((s) =>
          Array.from(s.options).some((o) => o.value === "pt-BR"),
        );
        select?.scrollIntoView({ block: "center" });
        select?.setAttribute("data-guide", "rv-language");
        return Boolean(select);
      });
      if (language) {
        await rec.zoomTo('[data-guide="rv-language"]', { margin: 220, maxZoom: 1.6 });
        await rec.moveTo('[data-guide="rv-language"]', 700);
        await rec.hold(3.5);
        await rec.zoomOut(400);
      } else {
        console.log("[release-video] 11: no language select", JSON.stringify(await runInPage(() => ({ tabs: Array.from(document.querySelectorAll('[role="tab"]')).map((e) => e.textContent?.trim()), selects: Array.from(document.querySelectorAll("select")).map((s) => Array.from(s.options).map((o) => o.value).join("|")) }))));
      }
      await rec.key("Escape", 600);
      await AppPage.resetShell();
      await done();
    }

    // 12 — the click track's fader.
    {
      const { rec, done } = scene("12-margen");
      await fitSong();
      const click = await runInPage(() => {
        document.querySelectorAll('[data-guide="rv-click-track"]').forEach((el) => el.removeAttribute("data-guide"));
        const el = Array.from(document.querySelectorAll(".lt-track-header")).find((e) =>
          /^click/i.test((e.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim()),
        );
        el?.setAttribute("data-guide", "rv-click-track");
        return Boolean(el);
      });
      if (click) {
        await rec.zoomTo('[data-guide="rv-click-track"]', { margin: 100, maxZoom: 1.8 });
        await rec.moveTo('[data-guide="rv-click-track"]', 700);
        await rec.hold(3);
        await rec.zoomOut(500);
      } else {
        await rec.hold(3);
      }
      await done();
    }

    // 13 — fixes card (narrated only as a whole).
    {
      const { rec, done } = scene("13-correcciones");
      await removeTitleCard();
      await listCard(TITLES.fixes, FIXES);
      await rec.hold(Math.max(10, durations["13-correcciones"] ?? 10));
      await done();
    }

    // 14 — end card.
    {
      const { rec, done } = scene("14-final");
      await removeTitleCard();
      await titleCard(TITLES.end[0], TITLES.end[1]);
      await rec.hold(durations["14-final"]);
      await done();
      await removeTitleCard();
    }
  });
});
