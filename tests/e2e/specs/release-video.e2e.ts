import { browser, $ } from "@wdio/globals";
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync } from "node:fs";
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
 * 1.20.0: tempo and key tracks, the click/grid tempo, medleys, the Grid menu,
 * clip trim handles, FLAC/MP3 render, collect files, custom voice guide
 * announcements, Ableton import and Portuguese, the click headroom.
 *
 *   LT_RELEASEVIDEO=1 LT_TUTORIAL_DIR=marketing/video-1.20.0 LT_SHOTS_SESSION=<COPY of a real session>  *     npx wdio run tests/e2e/wdio.conf.ts --spec tests/e2e/specs/release-video.e2e.ts --mochaOpts.timeout 2400000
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
const tutorialDir = path.resolve(process.env.LT_TUTORIAL_DIR ?? "marketing/video-1.20.0");
const golden = process.env.LT_SHOTS_SESSION ?? "";
const workDir = path.join(os.tmpdir(), "lt-release-video-session");
const session = golden ? path.join(workDir, path.basename(golden)) : "";
const only = (process.env.LT_TUTORIAL_SCENES ?? "").split(",").filter(Boolean);
/** LT_RV_SKIP=01-crossfade,02-ventana runs the rest without those (they take minutes). */
const skipped = (process.env.LT_RV_SKIP ?? "").split(",").filter(Boolean);
const loopback = path.join(repoRoot, "scripts", "tutorial-video", "loopback.py");
const TITLES = {
  intro: ["Novedades de LibreTracks 1.20.0", "Tempo y tono en la canción, medleys, rejilla, FLAC y MP3, recopilar archivos"],
  end: ["LibreTracks 1.20.0", "Gratis en libretracks.com"],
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
    try {
      durations = JSON.parse(readFileSync(path.join(tutorialDir, "narration", "durations.json"), "utf8"));
    } catch {
      durations = {}; // the promo montage cuts to its own voice: scenes last what they need
    }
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
      const song = (await regions()).find((r) => /^SANTOPORSIEMPRE/i.test(r.name));
      if (!song) throw new Error("the session has no SANTOPORSIEMPRE song");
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
    /** Best pair for the crossfade: 70 → 69.5 BPM, G → D (tempo gap under 1 %). */
    const PAIR = [/^SANTOPORSIEMPRE/i, /^Como en el Cielo/i];
    const songLike = async (re: RegExp) => {
      const song = (await regions()).find((r) => re.test(r.name));
      if (!song) throw new Error(`no song like ${re}`);
      return song;
    };
    const fitRegion = async (song: { startSeconds: number; endSeconds: number }) => {
      const zoom = 1500 / ((song.endSeconds - song.startSeconds) * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, song.startSeconds * zoom * 18 - 120) });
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

    // 01 — crossfade: wizard › add a second song › overlap seconds › create.
    if (!skipped.includes("01-crossfade")) {
      const { rec, done } = scene("01-crossfade");
      await rightClickSong(rec);
      await clickText(rec, menuItem, L("Crear medley"), 1500);
      if (!(await rectOf(".lt-medley-modal"))) throw new Error("01: no medley wizard");
      await rec.zoomTo(".lt-medley-modal", { margin: 30, maxZoom: 1.4 });
      await rec.hold(1.5);
      // The wizard starts with the song and its neighbours: keep exactly the pair.
      await runInPage(() => {
        const rows = Array.from(document.querySelectorAll(".lt-medley-modal ol > li"));
        rows.slice(2).forEach((row) => (row.querySelector("button[aria-label]:last-of-type") as HTMLElement | null)?.click());
      });
      await rec.hold(1.5);
      await runInPage(() => {
        const body = document.querySelector(".lt-medley-modal .lt-settings-modal-body") as HTMLElement | null;
        body?.scrollBy({ top: 600, behavior: "smooth" });
      });
      for (let i = 0; i < 20; i++) await rec.frame(1 / 15);
      const tagged = await runInPage(() => {
        const label = Array.from(document.querySelectorAll(".lt-medley-modal label")).find((l) =>
          /solape/i.test(l.querySelector("span")?.textContent ?? ""),
        );
        const input = label?.querySelector("input");
        input?.setAttribute("data-guide", "rv-overlap");
        return Boolean(input);
      });
      if (!tagged) throw new Error("01: no overlap field");
      await rec.click('[data-guide="rv-overlap"]', 500);
      await rec.type("16");
      await rec.hold(2);
      await rec.click(".lt-medley-modal .lt-update-modal-primary", 2500);
      await rec.zoomOut(400);
      await rec.hold(3);
      await AppPage.resetShell();
      await done();
    }

    // 02 — the crossfade window drawn on the ruler, then played across it.
    if (!skipped.includes("02-ventana")) {
      const { rec, done } = scene("02-ventana");
      const first = await songLike(PAIR[0]);
      const second = await songLike(PAIR[1]);
      const joinAt = second.startSeconds;
      const span = 32;
      const zoom = 1500 / (span * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, (joinAt - span * 0.22) * zoom * 18) });
      // The track list is per song: scroll it to the first song's own tracks so the waves show.
      const own = ((await AppPage.songView())?.tracks ?? []).filter((t) => !t.parentTrackId || true);
      const at = own.findIndex((t) => t.songRegionId === first.id);
      await runInPage((fraction: number) => {
        const header = document.querySelector(".lt-track-header");
        let el = header?.parentElement ?? null;
        while (el && el.scrollHeight <= el.clientHeight + 4) el = el.parentElement;
        if (el) el.scrollTop = Math.max(0, el.scrollHeight * fraction - 40);
      }, at > 0 ? at / own.length : 0);
      await browser.pause(1200);
      await rec.hold(3);
      // Context menu of the first song › «Crossfade con la siguiente».
      const band = await songBand();
      await rec.rightClick({ x: Math.min(band.x + band.w - 120, viewportW - 200), y: band.y + band.h / 2 }, 600);
      await rec.hold(0.8);
      const entry = await tagByText(menuItem, L("Crossfade con la siguiente"), "rv-xf").catch(() => "");
      if (entry) {
        await rec.moveTo(entry, 600);
        await rec.click(entry, 900);
        await rec.hold(3);
      }
      await rec.key("Escape", 500);
      await AppPage.resetShell();
      await invoke("seek_transport", { positionSeconds: Math.max(first.startSeconds, joinAt - 5) });
      await invoke("play_transport");
      await rec.realtime(21000);
      await invoke("pause_transport").catch(() => undefined);
      await done();
    }

    if (process.env.LT_RV_RENDER === "1") {
    // 03 — NOT a video scene: the app's own offline render of the medley (the
    // crossfade sounds exactly as live), saved through the system dialog by
    // scripts/tutorial-video/os-save-path.ps1. The montage cuts the join out of it.
    {
      const out = path.resolve(tutorialDir, "audio", "medley-render.wav");
      mkdirSync(path.dirname(out), { recursive: true });
      rmSync(out, { force: true });
      await fitSong();
      const band = await songBand();
      await browser
        .action("pointer", { id: "rv-r", parameters: { pointerType: "mouse" } })
        .move({ x: Math.round(Math.max(band.x, 0) + 260), y: Math.round(band.y + band.h / 2) })
        .down({ button: 2 })
        .up({ button: 2 })
        .perform();
      await browser.pause(800);
      // «Exportar ▸» opens a side menu: plain DOM clicks (a WebDriver click can hit its first item).
      const domClick = (label: string) =>
        runInPage((text: string) => {
          const items = Array.from(document.querySelectorAll(".lt-context-menu button")) as HTMLElement[];
          const hit = items.find((b) => (b.textContent ?? "").trim().toLowerCase().startsWith(text.toLowerCase()));
          hit?.click();
          return Boolean(hit);
        }, label);
      if (!(await domClick(L("Exportar")))) throw new Error("03: no Exportar submenu");
      await browser.pause(900);
      if (!(await domClick(L("Renderizar audio")))) throw new Error("03: no Renderizar audio item");
      await browser.waitUntil(async () => Boolean(await rectOf(".lt-render-modal")), { timeout: 10000 });
      // «Esta canción» renders that song alone; the join needs the whole timeline.
      await runInPage(() => {
        const label = Array.from(document.querySelectorAll(".lt-render-modal .lt-render-check")).find((l) =>
          /toda la sesi|whole session|entire/i.test(l.textContent ?? ""),
        );
        (label?.querySelector("input") as HTMLElement | null)?.click();
      });
      await browser.pause(1500);
      await runInPage(() => {
        const drop = Array.from(document.querySelectorAll(".lt-render-modal button")).find((b) =>
          /Quitar click/i.test(b.textContent ?? ""),
        ) as HTMLElement | undefined;
        drop?.click();
      });
      const helper = path.join(repoRoot, "scripts", "tutorial-video", "os-save-path.ps1");
      const dialog = spawn("powershell", ["-NoProfile", "-File", helper, "-Title", L("Renderizar audio"), "-Path", out], { stdio: "inherit" });
      await runInPage(() => {
        (document.querySelector(".lt-render-modal .lt-export-modal-actions .is-primary") as HTMLElement | null)?.click();
      });
      await browser.waitUntil(async () => existsSync(out) && statSync(out).size > 500_000_000 && (await rectOf(".lt-render-modal .lt-export-modal-actions .is-primary")) !== null && /Cerrar|Close|Hecho/i.test(await runInPage(() => document.querySelector(".lt-render-modal .lt-export-modal-actions .is-primary")?.textContent ?? "")), { timeout: 1500000, interval: 3000, timeoutMsg: "the render did not finish" });
      dialog.kill();
      console.log(`[release-video] 03: rendered ${out} (${statSync(out).size} bytes)`);
      await runInPage(() => (document.querySelector(".lt-render-modal .lt-export-modal-actions .is-primary") as HTMLElement | null)?.click());
    }
    }

    // 04 — Cue library: open the panel, open a pack, drag a cue onto the song, undo it in one step.
    if (!skipped.includes("04-cues")) {
      const { rec, done } = scene("04-cues");
      await runInPage(() => {
        const b = document.querySelector('[data-lt-tour="sidebar-cues"], button[aria-label*="Cues" i]') as HTMLElement | null;
        b?.click();
      });
      await rec.hold(2.5);
      // Open the first pack (its row's first button is the chevron).
      await runInPage(() => {
        const toggle = document.querySelector(".lt-cue-pack .lt-cue-row button") as HTMLElement | null;
        toggle?.click();
      });
      await rec.hold(2.5);
      const grip = ".lt-cue-pack-items .lt-cue-row-grip";
      if (await rectOf(grip)) {
        await fitSong();
        await rec.hold(1);
        const band = await songBand();
        const target = { x: band.x + band.w * 0.35, y: band.y + 230 };
        await rec.moveTo(grip, 800);
        await rec.hold(0.8);
        await rec.dragToCdp(target, 1500, { from: grip });
        await rec.hold(2);
        // The cue lands on a MIDI track made for it, at the end of the list: show it.
        const scrollTracks = (to: "end" | "start") =>
          runInPage((where: string) => {
            const header = document.querySelector(".lt-track-header");
            let el = header?.parentElement ?? null;
            while (el && el.scrollHeight <= el.clientHeight + 4) el = el.parentElement;
            if (el) el.scrollTo({ top: where === "end" ? el.scrollHeight : 0, behavior: "smooth" });
          }, to);
        await scrollTracks("end");
        for (let i = 0; i < 30; i++) await rec.frame(1 / 15);
        await rec.hold(2.5);
        await browser.keys(["Control", "z"]);
        await rec.hold(2.5);
        await scrollTracks("start");
      } else {
        console.log("[release-video] 04: no cue items in the first pack");
      }
      await AppPage.resetShell();
      await done();
    }

    // 05 — Focus mode in the Setlist view: hide the top bars, then bring them back.
    if (!skipped.includes("05-enfoque")) {
      const { rec, done } = scene("05-enfoque");
      const pickView = async (name: RegExp) => {
        await runInPage(() => (document.querySelector(".lt-view-mode-menu-button") as HTMLElement | null)?.click());
        await browser.pause(600);
        await runInPage((src: string) => {
          const re = new RegExp(src, "i");
          const item = Array.from(document.querySelectorAll(".lt-view-mode-menu-item")).find(
            (b) => re.test(b.textContent ?? "") || re.test(b.getAttribute("aria-label") ?? ""),
          );
          (item as HTMLElement | undefined)?.click();
        }, name.source);
        await browser.pause(1500);
      };
      await pickView(/setlist/);
      await rec.hold(3);
      const focus = ".lt-setlist-pane-toggle[aria-pressed]";
      const pane = await tagByText(".lt-setlist-pane-toggle", L("Enfoque"), "rv-focus").catch(() => "");
      if (pane) {
        await rec.moveTo(pane, 700);
        await rec.click(pane, 1200);
        await rec.hold(4);
        await runInPage(() => (document.querySelector(".lt-setlist-pane-toggle.is-active") as HTMLElement | null)?.click());
        await rec.hold(2.5);
      } else {
        console.log("[release-video] 05: no focus button", focus);
      }
      await pickView(/daw/);
      await done();
    }

    // 06 — Reference version: open the reference session, show the banner and a blocked edit.
    if (!skipped.includes("06-referencia")) {
      const { rec, done } = scene("06-referencia");
      const refSession = "C:/Users/otoni/Desktop/TestsLibreTracks/TestReferencia/TestReferencia.ltsession";
      await AppPage.reopenSessionUntil(refSession, (song) => song.tracks.length > 0, 120_000);
      await AppPage.resetShell();
      await browser.pause(2500);
      await rec.hold(4);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-reference.png"));
      await done();
      await AppPage.reopenSessionUntil(session, (song) => song.tracks.length >= 5, 180_000);
    }



    // 07 — Anacrusa: the lyrics editor's «show this part N beats before its marker».
    if (!skipped.includes("07-anacrusa")) {
      const { rec, done } = scene("07-anacrusa");
      await runInPage(() => (document.querySelector(".lt-view-mode-menu-button") as HTMLElement | null)?.click());
      await browser.pause(600);
      await runInPage(() => {
        const item = Array.from(document.querySelectorAll(".lt-view-mode-menu-item")).find((b) => /setlist/i.test(b.textContent ?? ""));
        (item as HTMLElement | undefined)?.click();
      });
      await browser.pause(1800);
      await runInPage(() => {
        const b = Array.from(document.querySelectorAll(".lt-setlist-pane-toggle")).find((x) => (x.textContent ?? "").trim().endsWith("Letra"));
        (b as HTMLElement | undefined)?.click();
      });
      await rec.hold(2.5);
      await runInPage(() => {
        const b = Array.from(document.querySelectorAll("button")).find((x) => (x.textContent ?? "").includes("edit_note"));
        (b as HTMLElement | undefined)?.click();
      });
      await rec.hold(3);
      // Pick «02 Verso» in the parts list.
      await runInPage(() => {
        const row = Array.from(document.querySelectorAll(".lt-simple-lyrics-part")).find((x) => /^02\s*Verso/i.test((x.textContent ?? "").trim()));
        (row as HTMLElement | undefined)?.click();
      });
      await rec.hold(2.5);
      const lead = await runInPage(() => {
        const sel = Array.from(document.querySelectorAll(".lt-chart-editor select")).find((x) => /antes de/i.test(x.getAttribute("aria-label") ?? ""));
        sel?.setAttribute("data-guide", "rv-lead");
        return Boolean(sel);
      });
      if (lead) {
        const sel = await $('[data-guide="rv-lead"]');
        await rec.moveTo('[data-guide="rv-lead"]', 800);
        await rec.hold(1.5);
        // A native <select> never shows its list in a frame: step through the values.
        for (const index of [1, 2, 3]) {
          await sel.selectByIndex(index);
          await rec.hold(2);
        }
        await sel.selectByIndex(0);
        await rec.hold(1);
      } else {
        console.log("[release-video] 07: no lead select");
        await browser.saveScreenshot(path.join(tutorialDir, "explore-anacrusa.png"));
      }
      // Cancel: nothing is saved.
      await runInPage(() => {
        const b = Array.from(document.querySelectorAll(".lt-chart-editor button")).find((x) => /^Cancelar$/i.test((x.textContent ?? "").trim()));
        (b as HTMLElement | undefined)?.click();
      });
      await rec.hold(1);
      await runInPage(() => (document.querySelector(".lt-view-mode-menu-button") as HTMLElement | null)?.click());
      await browser.pause(600);
      await runInPage(() => {
        const item = Array.from(document.querySelectorAll(".lt-view-mode-menu-item")).find((b) => /daw/i.test(b.textContent ?? ""));
        (item as HTMLElement | undefined)?.click();
      });
      await done();
    }

    // This computer's projection target is not part of the story: hide its alert.
    await runInPage(() => {
      const style = document.createElement("style");
      style.textContent = "[class*=lyrics-status], [class*=lyrics-pill] { display: none !important; }";
      document.head.append(style);
    });

    // 09 — Tempo ramps: the tempo lane, two points, and the ramp between them.
    if (!skipped.includes("09-rampas")) {
      const song = await firstSong();
      const header = ".lt-track-header.is-tempo";
      if (!(await rectOf(header))) {
        const plain = await rectOf(plainHeader);
        if (!plain) throw new Error("09: no track header");
        await browser
          .action("pointer", { id: "rv-mouse", parameters: { pointerType: "mouse" } })
          .move({ x: Math.round(plain.x + plain.w * 0.4), y: Math.round(plain.y + plain.h / 2) })
          .down({ button: 2 })
          .up({ button: 2 })
          .perform();
        await browser.pause(600);
        await (await $(await tagByText(menuItem, L("Añadir pista de tempo"), "rv-add-tempo"))).click();
        await browser.pause(1200);
      }
      // A close look at the middle of the song: two points a few bars apart.
      const from = song.startSeconds + 60;
      const until = from + 16;
      const zoom = 1300 / (36 * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, (from - 8) * zoom * 18) });
      await runInPage((sel: string) => document.querySelector(sel)?.scrollIntoView({ block: "center" }), header);
      await browser.pause(800);
      const overlay = async () => {
        const box = await rectOf(".lt-track-lane.is-tempo .lt-tempo-lane-overlay, .lt-tempo-lane-overlay");
        if (!box) throw new Error("09: no tempo lane");
        return box;
      };
      const { rec, done } = scene("09-rampas");
      const at = async (seconds: number, fy: number) => {
        const lane = await overlay();
        const cam = await AppPage.timelineView();
        return { x: lane.x + seconds * cam.zoomLevel * 18 - cam.cameraX, y: lane.y + lane.h * fy };
      };
      await rec.hold(1.2);
      await doubleClickAt(rec, await at(from, 0.5));
      await rec.hold(0.8);
      await doubleClickAt(rec, await at(until, 0.22));
      await rec.hold(1);
      const points = (await AppPage.songView())!.tempoMarkers
        .filter((m) => m.startSeconds > song.startSeconds + 5)
        .sort((x, y) => x.startSeconds - y.startSeconds);
      console.log(`[release-video] 09: points ${JSON.stringify(points)}`);
      const mid = await at((from + until) / 2, 0.8);
      await rec.rightClick(mid);
      await rec.hold(0.8);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-rampas-menu.png"));
      await clickText(rec, menuItem, L("Rampa hasta el siguiente punto"), 1200);
      await rec.hold(3.5);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-rampas.png"));
      await done();
    }

    // 10 — Languages: Settings › General › More languages, and the list of the
    // languages «Analyze song» understands. Nothing is downloaded or saved.
    if (!skipped.includes("10-idiomas")) {
      const { rec, done } = scene("10-idiomas");
      await runInPage(() => {
        const b = Array.from(document.querySelectorAll("button")).find((x) => /configur/i.test((x.getAttribute("aria-label") ?? "") + (x.textContent ?? "")) && x.closest("nav, aside, [class*=sidebar]"));
        (b as HTMLElement | undefined)?.click();
      });
      await browser.pause(1200);
      await runInPage((label: string) => {
        // The tab's text also carries its icon's name ("Generalchevron_right").
        const t = Array.from(document.querySelectorAll(".lt-modal-backdrop button, [role=tab]")).find((x) => (x.textContent ?? "").trim().startsWith(label));
        (t as HTMLElement | undefined)?.click();
      }, L("General"));
      await browser.pause(800);
      const show = await tagByText(".lt-settings-field button", L("Ver idiomas"), "rv-langs").catch(() => "");
      if (show) {
        await runInPage((sel: string) => document.querySelector(sel)?.scrollIntoView({ block: "center" }), show);
        await rec.hold(1);
        await rec.click(show, 1000);
        await browser.waitUntil(async () => (await rectOf(".lt-language-packs li")) !== null, { timeout: 30_000, timeoutMsg: "10: the language list did not load" });
      }
      await runInPage(() => document.querySelector(".lt-language-packs")?.scrollIntoView({ block: "center" }));
      await rec.hold(1.5);
      const first = await tagByText(".lt-language-packs button", L("Descargar"), "rv-download").catch(() => "");
      if (first) await rec.moveTo(first, 900);
      await rec.hold(2.5);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-idiomas.png"));
      await AppPage.resetShell();
      await fitSong();
      await rightClickSong(rec);
      await clickText(rec, menuItem, L("Analizar canción"), 1500);
      await rec.hold(3);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-analizar.png"));
      await done();
      await browser.keys(["Escape"]);
      await AppPage.resetShell();
    }

    // 08 — AI assistant (MCP): Settings › «Asistente IA», turn it on, show how to connect and the activity log.
    // The token is a secret: every text node and input in the page that looks like one is masked while recording.
    if (!skipped.includes("08-mcp")) {
      const { rec, done } = scene("08-mcp");
      await runInPage(() => {
        const mask = () => {
          const long = /[A-Za-z0-9_\-]{24,}/g;
          const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
          for (let n = walker.nextNode(); n; n = walker.nextNode()) {
            if (long.test(n.nodeValue ?? "") && /token|bearer|authorization|libretracks_mcp/i.test((n.parentElement?.closest("section, div, pre, code")?.textContent ?? "") + (n.nodeValue ?? ""))) {
              n.nodeValue = (n.nodeValue ?? "").replace(/[A-Za-z0-9_\-]{24,}/g, "••••••••••••••••");
            }
            long.lastIndex = 0;
          }
          document.querySelectorAll("input").forEach((i) => {
            const el = i as HTMLInputElement;
            if (/^[A-Za-z0-9_\-]{24,}$/.test(el.value)) el.type = "password";
          });
        };
        (window as unknown as { __rvMask?: MutationObserver }).__rvMask?.disconnect();
        const obs = new MutationObserver(mask);
        obs.observe(document.body, { childList: true, subtree: true, characterData: true });
        (window as unknown as { __rvMask?: MutationObserver }).__rvMask = obs;
        mask();
      });
      await runInPage(() => {
        const b = Array.from(document.querySelectorAll("button")).find((x) => /configur/i.test((x.getAttribute("aria-label") ?? "") + (x.textContent ?? "")) && x.closest("nav, aside, [class*=sidebar]"));
        (b as HTMLElement | undefined)?.click();
      });
      await rec.hold(2.5);
      await runInPage(() => {
        const t = Array.from(document.querySelectorAll("button, [role=tab]")).find((x) => /asistente ia/i.test(x.textContent ?? ""));
        (t as HTMLElement | undefined)?.click();
      });
      await rec.hold(4);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-mcp-1.png"));
      // Turn it on.
      await runInPage(() => {
        const label = Array.from(document.querySelectorAll("label")).find((l) => /activar el asistente ia/i.test(l.textContent ?? ""));
        (label?.querySelector("input") as HTMLElement | null)?.click();
      });
      await rec.hold(4);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-mcp-2.png"));
      await runInPage(() => {
        const el = Array.from(document.querySelectorAll("h3, h4, legend, label, span")).find((x) => /conecta tu ia/i.test(x.textContent ?? ""));
        el?.scrollIntoView({ behavior: "smooth", block: "start" });
      });
      for (let i = 0; i < 20; i++) await rec.frame(1 / 15);
      await rec.hold(4);
      await browser.saveScreenshot(path.join(tutorialDir, "explore-mcp-3.png"));
      await done();
    }

  });
});
