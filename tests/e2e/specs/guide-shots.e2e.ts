import { browser, $ } from "@wdio/globals";
import { copyFileSync, cpSync, linkSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import sharp from "sharp";
import AppPage from "../pageobjects/app.page.js";
import { useAppLocale } from "../utils/appLocale.js";
import { parkOsCursor } from "../utils/osCursor.js";
import { Recorder } from "../utils/record.js";
import { L, Lre, UI_LANG } from "../utils/uiText.js";
import {
  annotate,
  clearAnnotations,
  rectOf,
  runInPage,
  unionBox,
  type Box,
  type Mark,
} from "../utils/annotate.js";

/**
 * Not a test — the screenshot harness for the USER GUIDE on the website.
 * Sibling of doc-shots.e2e.ts, but every image here is meant to explain a
 * control, so most captures carry callouts drawn over the live UI
 * (utils/annotate.ts) and are cropped to the area they explain: the docs
 * column is ~900px wide, and a full 1600px window shrunk into it is unreadable.
 *
 * Skipped unless LT_GUIDESHOTS=1. Run with:
 *
 *   LT_GUIDESHOTS=1 LT_SHOTS_SESSION=<copy of a real .ltsession> \
 *     npx wdio run tests/e2e/wdio.conf.ts --spec tests/e2e/specs/guide-shots.e2e.ts
 *
 * LT_SHOTS_SESSION is copied to a temp folder before every run, so the
 * original is never written to.
 */

const repoRoot = path.resolve(__dirname, "..", "..", "..");
// LT_SHOTS_SESSION is the GOLDEN copy: every run works on a fresh copy of its
// folder, because several captures edit the session (create a folder, drop a
// song) and the next run must start from the same state.
const golden = process.env.LT_SHOTS_SESSION ?? "";
const workDir = path.join(os.tmpdir(), "lt-guide-session");
const session = golden ? path.join(workDir, path.basename(golden)) : "";
const outDir =
  process.env.LT_GUIDESHOTS_DIR ??
  path.join(repoRoot, "apps", "website", "public", "guide", UI_LANG === "en" ? "desktop-en" : "desktop");
// Undoes the language switch of an English run (see useAppLocale).
let restoreLocale: (() => Promise<void>) | null = null;

const tour = (id: string) => `[data-lt-tour="${id}"]`;
const transportButton = (n: number) => `.lt-transport-buttons > button:nth-of-type(${n})`;

type Crop = Box | { selector: string; margin?: number } | { marks: number };

/** Chrome DevTools Protocol through msedgedriver's vendor endpoint. */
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

async function viewport() {
  return runInPage(() => ({
    w: window.innerWidth,
    h: window.innerHeight,
    dpr: window.devicePixelRatio || 1,
  }));
}

/**
 * Runs `fn` with the emulated viewport `height` px tall, then puts the real
 * one back. For a dialog taller than the screen (it would scroll and cut its
 * last options). Only for captures: pointer actions land off while the
 * emulated viewport is larger than the window.
 */
async function withTallViewport(height: number, fn: () => Promise<void>) {
  const real = await viewport();
  const dpr = Number(process.env.LT_GUIDESHOTS_DPR || real.dpr || 1);
  await cdp("Emulation.setDeviceMetricsOverride", {
    width: real.w, height: Math.max(real.h, height), deviceScaleFactor: dpr, mobile: false,
  });
  await browser.pause(800);
  try {
    await fn();
  } finally {
    if (process.env.LT_GUIDESHOTS_DPR) {
      await cdp("Emulation.setDeviceMetricsOverride", {
        width: real.w, height: real.h, deviceScaleFactor: dpr, mobile: false,
      });
    } else {
      await cdp("Emulation.clearDeviceMetricsOverride");
    }
    await browser.pause(500);
  }
}

/** Where shot() writes; the phone-layout step points it at the mobile set. */
let shotDir = outDir;

async function shot(name: string, crop?: Crop, drawn: Box[] = []) {
  await browser.pause(600);
  const file = path.join(shotDir, `${name}.png`);
  const png = Buffer.from(await browser.takeScreenshot(), "base64");
  if (!crop) {
    await sharp(png).toFile(file);
  } else {
    const vp = await viewport();
    let box: Box;
    if ("marks" in crop) {
      box = unionBox(drawn, crop.marks, vp);
    } else if ("selector" in crop) {
      const r = await rectOf(crop.selector);
      if (!r) throw new Error(`crop: ${crop.selector} not visible`);
      box = unionBox([r, ...drawn], crop.margin ?? 16, vp);
    } else {
      box = crop;
    }
    const s = vp.dpr;
    await sharp(png)
      .extract({
        left: Math.round(box.x * s),
        top: Math.round(box.y * s),
        width: Math.round(box.w * s),
        height: Math.round(box.h * s),
      })
      .toFile(file);
  }
  console.log(`[guideshots] wrote ${name}.png`);
}

async function annotatedShot(
  name: string,
  marks: Mark[],
  opts: { style?: "callouts" | "spotlight"; crop?: Crop } = {},
) {
  const drawn = await annotate(marks, { style: opts.style });
  await shot(name, opts.crop, drawn);
  await clearAnnotations();
}

/** Puts data-guide=<name> on the nth visible match, so marks can target inside it. */
async function tag(selector: string, name: string, nth = 0) {
  const ok = await runInPage(
    (sel: string, tagName: string, index: number) => {
      document
        .querySelectorAll(`[data-guide="${tagName}"]`)
        .forEach((el) => el.removeAttribute("data-guide"));
      const el = Array.from(document.querySelectorAll(sel)).filter((e) => {
        const r = e.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })[index];
      if (!el) return false;
      el.setAttribute("data-guide", tagName);
      return true;
    },
    selector,
    name,
    nth,
  );
  if (!ok) throw new Error(`tag: ${selector}[${nth}] not visible`);
  return `[data-guide="${name}"]`;
}

/** data-guide=<name> on the nth visible match whose text contains `text`. */
async function tagByText(selector: string, text: string, name: string) {
  const ok = await runInPage(
    (sel: string, needle: string, tagName: string) => {
      document
        .querySelectorAll(`[data-guide="${tagName}"]`)
        .forEach((el) => el.removeAttribute("data-guide"));
      const el = Array.from(document.querySelectorAll(sel)).find((e) => {
        const r = e.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && (e.textContent ?? "").toLowerCase().includes(needle.toLowerCase());
      });
      if (!el) return false;
      el.setAttribute("data-guide", tagName);
      return true;
    },
    selector,
    text,
    name,
  );
  if (!ok) throw new Error(`tagByText: ${selector} "${text}" not visible`);
  return `[data-guide="${name}"]`;
}

/** Opens the working session unless it is already on screen. */
/** Raw Tauri command from the page (the app's own `invokeCommand`). */
function invokeCommand(cmd: string, args: Record<string, unknown> = {}) {
  return browser.executeAsync(
    (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
      const w = window as unknown as {
        __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> };
      };
      w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
    },
    cmd,
    args,
  );
}

type ShotsSong = {
  tracks: Array<{ id: string; name: string; kind: string }>;
  sectionMarkers?: Array<{ startSeconds: number }>;
  midiClips?: Array<{ trackId: string }>;
  automationCues?: unknown[];
};

/**
 * The MIDI and automation captures need a MIDI track with a clip and an
 * automation cue. The shots session has neither (the older one it replaced
 * did), so they are written into the session COPY here, on a section marker
 * near the start and with a lead time, which is what the guide explains.
 * Then the session is saved and reopened so the UI shows them. Idempotent.
 */
async function ensureMidiAndCue() {
  let song = (await AppPage.songView()) as unknown as ShotsSong | null;
  if (!song) throw new Error("no song loaded");
  const hasMidi = (song.midiClips ?? []).length > 0;
  const hasCue = (song.automationCues ?? []).length > 0;
  if (hasMidi && hasCue) return;
  const markers = [...(song.sectionMarkers ?? [])].sort((a, b) => a.startSeconds - b.startSeconds);
  const at = markers.find((m) => m.startSeconds > 2 && m.startSeconds < 60)?.startSeconds ?? 16;
  const english = UI_LANG === "en";
  if (!hasMidi) {
    if (!song.tracks.some((t) => t.kind === "midi")) {
      await invokeCommand("create_track", { name: "MIDI Luces", kind: "midi", insertAfterTrackId: null, parentTrackId: null });
      song = (await AppPage.songView()) as unknown as ShotsSong;
    }
    const midiTrack = song.tracks.find((t) => t.kind === "midi");
    await invokeCommand("upsert_midi_clip", {
      clip: {
        id: "guide_midi_lyrics",
        trackId: midiTrack?.id,
        timelineStartSeconds: at,
        name: english ? "Verse 2 lyrics" : "Letra verso 2",
        events: [
          { id: "e1", atSeconds: 0, channel: null, kind: { type: "programChange", program: 4 } },
          { id: "e2", atSeconds: 0, channel: null, kind: { type: "note", note: 60, velocity: 100, durationSeconds: 0.5 } },
        ],
        color: null,
        lead: { unit: "bars", count: 1 },
      },
    });
  }
  if (!hasCue) {
    await invokeCommand("add_automation_track", { afterTrackId: null });
    const audioTrack = song.tracks.find((t) => t.kind === "audio");
    await invokeCommand("upsert_automation_cue", {
      cue: {
        id: "guide_cue_scene",
        name: english ? "Chorus mix" : "Mezcla del coro",
        atSeconds: at,
        enabled: true,
        maxRuns: null,
        actions: audioTrack ? [{ type: "setTrackMute", trackId: audioTrack.id, muted: true }] : [],
        lead: { unit: "beats", count: 1 },
      },
    });
  }
  await invokeCommand("save_project");
  await AppPage.reopenSessionUntil(
    session,
    (s) => {
      const view = s as unknown as ShotsSong;
      return (view.midiClips ?? []).length > 0 && (view.automationCues ?? []).length > 0;
    },
    180_000,
  );
  await AppPage.resetShell();
  await browser.pause(3000);
  await dismissVideoNotice();
}

/**
 * The song a step frames: by name in the session it was written for, or the
 * nth song by position in any other (the shots session gets replaced).
 */
function songOrFallback<T extends { name: string; startSeconds: number }>(regions: T[], name: string, nth: number): T {
  const named = regions.find((r) => r.name === name);
  if (named) return named;
  const sorted = [...regions].sort((a, b) => a.startSeconds - b.startSeconds);
  const pick = sorted[Math.min(nth, sorted.length - 1)];
  if (!pick) throw new Error(`no song for "${name}"`);
  return pick;
}

async function ensureSession() {
  if (await rectOf(".lt-timeline-shell")) return;
  await AppPage.reopenSessionUntil(session, (s) => s.tracks.length >= 5, 180_000);
  await AppPage.resetShell();
  await browser.pause(5000);
  await dismissVideoNotice();
}

/** «Ahora no» on the "this session has video" notice, if it is up. */
async function dismissVideoNotice() {
  await runInPage(() => {
    const notice = document.querySelector(".lt-video-setup-notice");
    const buttons = notice ? Array.from(notice.querySelectorAll("button")) : [];
    (buttons[buttons.length - 1] as HTMLButtonElement | undefined)?.click();
  });
}

/** Like tagByText, but the trimmed text must equal `text` ("Coro", not "Pre Coro"). */
async function tagByExactText(selector: string, text: string, name: string) {
  const ok = await runInPage(
    (sel: string, needle: string, tagName: string) => {
      document.querySelectorAll(`[data-guide="${tagName}"]`).forEach((el) => el.removeAttribute("data-guide"));
      const el = Array.from(document.querySelectorAll(sel)).find((e) => {
        const r = e.getBoundingClientRect();
        const label = (e.textContent ?? "").replace(/[▸›]/g, "").trim().toLowerCase();
        return r.width > 0 && r.height > 0 && label === needle.toLowerCase();
      });
      if (!el) return false;
      el.setAttribute("data-guide", tagName);
      return true;
    },
    selector,
    text,
    name,
  );
  if (!ok) throw new Error(`tagByExactText: ${selector} "${text}" not visible`);
  return `[data-guide="${name}"]`;
}

async function setTimelineView(view: { cameraX?: number; zoomLevel?: number }) {
  await runInPage(
    (v: { cameraX?: number; zoomLevel?: number }) =>
      (window as unknown as { __ltE2E: { setTimelineView: (x: unknown) => void } }).__ltE2E.setTimelineView(v),
    view,
  );
  await browser.pause(800);
  const now = await runInPage(() =>
    (window as unknown as { __ltE2E: { getTimelineView: () => unknown } }).__ltE2E.getTimelineView(),
  );
  console.log(`[guideshots] timeline view ${JSON.stringify(view)} -> ${JSON.stringify(now)}`);
}

async function rightClickAt(x: number, y: number) {
  // The emulated viewport (1920x1080) can be larger than the real window,
  // which Windows clamps to the screen; WebDriver refuses pointer moves
  // outside the real one.
  const win = await browser.getWindowRect();
  x = Math.min(x, win.width - 30);
  y = Math.min(y, win.height - 70);
  await browser
    .action("pointer", { id: "guide-mouse", parameters: { pointerType: "mouse" } })
    .move({ x: Math.round(x), y: Math.round(y) })
    .down({ button: 2 })
    .up({ button: 2 })
    .perform();
  await browser.pause(500);
}

async function rightClick(selector: string, at: { fx?: number; fy?: number } = {}) {
  const r = await rectOf(selector);
  if (!r) throw new Error(`rightClick: ${selector} not visible`);
  await rightClickAt(r.x + r.w * (at.fx ?? 0.5), r.y + r.h * (at.fy ?? 0.5));
}

/**
 * Menu entries for features that exist in the build but are not announced
 * yet. Hidden from the guide captures until the feature is public; remove an
 * entry here when it ships (song arrangements shipped in 1.14.0).
 */
const UNANNOUNCED_MENU_ITEMS: string[] = [];

async function hideUnannouncedMenuItems() {
  if (!UNANNOUNCED_MENU_ITEMS.length) return;
  await runInPage((labels: string[]) => {
    document.querySelectorAll<HTMLElement>(".lt-context-menu button").forEach((el) => {
      if (labels.includes((el.textContent ?? "").trim())) el.style.display = "none";
    });
  }, UNANNOUNCED_MENU_ITEMS);
}

/** Context menu + the element it was opened on, everything else dimmed. */
async function menuShot(name: string, origin: string | null) {
  if (!(await rectOf(".lt-context-menu"))) {
    console.log(`[guideshots] SKIPPED ${name}: no context menu opened`);
    return;
  }
  await hideUnannouncedMenuItems();
  const marks: Mark[] = [{ selector: ".lt-context-menu", pad: 2 }];
  // Lit but not outlined: an outline would cross the menu's own text when
  // the two overlap.
  if (origin) marks.push({ selector: origin, pad: 2, noBox: true });
  await annotatedShot(name, marks, { style: "spotlight", crop: { marks: 40 } });
  await browser.keys(["Escape"]);
  await browser.pause(300);
}

async function openToolbarGroup(id: string) {
  await (await $(`${tour(id)} .lt-control-popover-trigger`)).click();
  await browser.pause(500);
}

async function closeToolbarGroup(id: string) {
  const trigger = await $(`${tour(id)} .lt-control-popover-trigger`);
  if ((await trigger.getAttribute("aria-expanded")) === "true") await trigger.click();
  await browser.pause(300);
}

async function toolbarPanelShot(id: string, name: string) {
  await openToolbarGroup(id);
  await annotatedShot(
    name,
    [
      { selector: tour(id), pad: 2 },
      { selector: ".lt-control-popover-panel", pad: 2 },
    ],
    { style: "spotlight", crop: { marks: 30 } },
  );
  await closeToolbarGroup(id);
}

/** Opens a topbar popover by its arrow and captures it, a screenful at a time. */
async function popoverShots(splitId: string, name: string) {
  // Voice guide and pads hide their settings while off: switch them on
  // for the capture and back off afterwards.
  const toggle = await $(`${tour(splitId)} > button:nth-of-type(1)`);
  const wasOn = ((await toggle.getAttribute("class")) ?? "").includes("is-active");
  if (!wasOn && splitId !== "topbar-metronome") {
    await toggle.click();
    await browser.pause(1200);
  }
  await (await $(`${tour(splitId)} > button:nth-of-type(2)`)).click();
  await browser.pause(800);
  const pages = await runInPage(() => {
    const panel = document.querySelector(".lt-pads-popover") as HTMLElement | null;
    if (!panel) return 0;
    const scroller =
      (Array.from(panel.querySelectorAll<HTMLElement>("*")).find((el) => el.scrollHeight > el.clientHeight + 8 &&
        getComputedStyle(el).overflowY !== "visible") ?? panel);
    scroller.setAttribute("data-guide", "pop-scroller");
    scroller.scrollTop = 0;
    const overflow = scroller.scrollHeight - scroller.clientHeight;
    return overflow <= 8 ? 1 : Math.min(4, 1 + Math.ceil(overflow / (scroller.clientHeight - 60)));
  });
  if (!pages) throw new Error(`${name}: popover did not open`);
  for (let page = 0; page < pages; page++) {
    await runInPage((p: number) => {
      const sc = document.querySelector('[data-guide="pop-scroller"]') as HTMLElement | null;
      if (sc) sc.scrollTop = p * (sc.clientHeight - 60);
    }, page);
    await browser.pause(300);
    await annotatedShot(`${name}${pages > 1 ? `-${page + 1}` : ""}`, [{ selector: ".lt-pads-popover", pad: 2 }], {
      style: "spotlight",
      crop: { marks: 24 },
    });
  }
  await browser.keys(["Escape"]);
  await browser.pause(400);
  if (!wasOn && splitId !== "topbar-metronome") {
    await toggle.click();
    await browser.pause(600);
  }
}

describe("user guide screenshots", function () {
  before(async function () {
    if (process.env.LT_GUIDESHOTS !== "1") {
      this.skip();
    }
    if (!golden) throw new Error("LT_SHOTS_SESSION is required");
    rmSync(workDir, { recursive: true, force: true });
    cpSync(path.dirname(golden), workDir, { recursive: true });
    mkdirSync(outDir, { recursive: true });
    await AppPage.waitUntilBooted();
    if (UI_LANG === "en") {
      restoreLocale = await useAppLocale("en");
      await AppPage.waitUntilBooted();
    }
    // As big as the screen allows, and never past it: with one 1080p monitor
    // Windows did NOT clamp a 1940x1140 window, and every pointer action
    // beyond the screen edge was lost (menus that never opened, drags that
    // never landed).
    const avail = await runInPage(() => ({ w: window.screen.availWidth, h: window.screen.availHeight }));
    await browser.setWindowRect(0, 0, Math.min(1940, avail.w), Math.min(1140, avail.h));
    // Windows clamps the window to the screen, so the real viewport is a bit
    // shorter than 1080. The emulated one must match it exactly: if it is
    // larger the page is scaled to fit and every pointer action lands a few
    // pixels off — harmless on a big button, fatal on a drop target.
    const real = await runInPage(() => ({ w: window.innerWidth, h: window.innerHeight }));
    if (process.env.LT_GUIDESHOTS_DPR) {
      await cdp("Emulation.setDeviceMetricsOverride", {
        width: real.w,
        height: real.h,
        deviceScaleFactor: Number(process.env.LT_GUIDESHOTS_DPR),
        mobile: false,
      });
    }
    console.log("[guideshots] viewport", JSON.stringify(await viewport()));
  });

  // The real mouse over the window breaks the synthetic drags (osCursor.ts).
  // A step that died mid-drag leaves the synthetic button held down, and
  // every right-click after it opened nothing: release it before each step.
  beforeEach(async function () {
    await browser.releaseActions().catch(() => undefined);
    await browser.keys(["Escape"]).catch(() => undefined);
    await parkOsCursor();
    // The shots session carries a video track, so with no projector set up
    // the app offers to configure one: keep that notice out of every shot
    // except the video step's own («Ahora no» only hides it in memory).
    if (!/video/i.test(this.currentTest?.title ?? "")) await dismissVideoNotice();
  });

  after(async () => {
    await restoreLocale?.();
  });

  it("landing", async () => {
    await browser.pause(1500);
    await annotatedShot(
      "landing-overview",
      [
        { selector: tour("landing-create"), n: 1 },
        { selector: tour("landing-open"), n: 2 },
        { selector: tour("landing-import"), n: 3 },
        { selector: tour("landing-import-external"), n: 4 },
        { selector: tour("landing-cloud"), n: 5 },
        { selector: ".lt-empty-state-templates", n: 6, pad: 6 },
      ],
      { crop: { selector: ".lt-empty-state-card", margin: 20 } },
    );
  });

  it("daw screen", async () => {
    await AppPage.reopenSessionUntil(session, (s) => s.tracks.length >= 5, 180_000);
    await AppPage.resetShell();
    await browser.pause(6000);

    // Zones of the whole window, full frame: the page shows it at column
    // width and the reader clicks to zoom.
    await annotatedShot("daw-zones", [
      { selector: tour("topbar-file-menu"), n: 1 },
      { selector: tour("topbar-tempo"), n: 2 },
      { selector: ".lt-transport-buttons", n: 3 },
      { selector: ".lt-transport-readout", n: 4 },
      { selector: ".lt-resource-meter", n: 5 },
      { selector: ".lt-side-nav", n: 6, pad: 0 },
      { selector: ".lt-timeline-topline", n: 7, pad: 0 },
      { selector: tour("timeline-ruler"), n: 8, pad: 0 },
      { selector: tour("track-headers"), n: 9, pad: 0 },
      { selector: ".lt-track-layers", n: 10, pad: -3 },
    ]);

    const split = (id: string, n: number) => `${tour(id)} > button:nth-of-type(${n})`;
    await annotatedShot(
      "topbar-left",
      [
        { selector: tour("topbar-file-menu"), n: 1 },
        { selector: tour("topbar-tempo"), n: 2 },
        { selector: ".lt-tap-tempo-button", n: 3 },
        { selector: tour("topbar-time-signature"), n: 4 },
        { selector: ".lt-topbar-history > button:nth-of-type(1)", n: 5, badge: "below" },
        { selector: ".lt-topbar-history > button:nth-of-type(2)", n: 6, badge: "below" },
      ],
      { crop: { marks: 14 } },
    );

    await annotatedShot(
      "topbar-transport",
      [
        { selector: transportButton(1), n: 1, badge: "below", pad: 1 },
        { selector: transportButton(2), n: 2, badge: "below", pad: 1 },
        // 3 is «Fade out y parar», between Stop and Play since 2026-10.
        { selector: transportButton(3), n: 3, badge: "below", pad: 1 },
        { selector: transportButton(4), n: 4, badge: "below", pad: 1 },
        { selector: transportButton(5), n: 5, badge: "below", pad: 1 },
        { selector: split("topbar-metronome", 1), n: 6, badge: "below", pad: 1 },
        { selector: split("topbar-metronome", 2), n: 7, badge: "below", pad: 1 },
        { selector: split("topbar-voice-guide", 1), n: 8, badge: "below", pad: 1 },
        { selector: split("topbar-voice-guide", 2), n: 9, badge: "below", pad: 1 },
        { selector: split("topbar-pads", 1), n: 10, badge: "below", pad: 1 },
        { selector: split("topbar-pads", 2), n: 11, badge: "below", pad: 1 },
        { selector: ".lt-transport-buttons > button:last-of-type", n: 12, badge: "below" },
      ],
      { crop: { marks: 14 } },
    );

    await annotatedShot(
      "topbar-right",
      [
        { selector: ".lt-resource-meter", n: 1 },
        { selector: ".lt-transport-readout .lt-readout-block:nth-of-type(1)", n: 2, badge: "below" },
        { selector: ".lt-transport-readout .lt-readout-block:nth-of-type(2)", n: 3, badge: "below" },
        { selector: ".lt-transport-readout .lt-readout-block:nth-of-type(3)", n: 4, badge: "below" },
        { selector: ".lt-transport-readout .lt-readout-block:nth-of-type(4)", n: 5, badge: "below" },
        { selector: ".lt-transport-readout .transport-pill", n: 6, badge: "below" },
      ],
      { crop: { marks: 14 } },
    );

    await (await $(`${tour("topbar-file-menu")} .lt-top-menu-trigger`)).click();
    await browser.pause(500);
    await annotatedShot("file-menu", [{ selector: ".lt-top-menu-dropdown", pad: 2 }], {
      style: "spotlight",
      crop: { selector: ".lt-top-menu-dropdown", margin: 40 },
    });
    await browser.keys(["Escape"]);
  });

  it("clip: metronome settings", async () => {
    const rec = new Recorder(cdp, "metronome-settings", { x: 780, y: 0, w: 960, h: 640 }, outDir);
    await rec.hold(0.6);
    await rec.click(`${tour("topbar-metronome")} > button:nth-of-type(2)`);
    await rec.hold(2.2);
    await rec.moveTo({ x: 1500, y: 480 }, 600);
    await rec.hold(1.2);
    await rec.encode();
    await browser.keys(["Escape"]);
  });

  it("toolbar", async () => {
    await ensureSession();
    // One 1920px row is unreadable at column width: two halves, numbering
    // continued from the first into the second. The view switcher is one
    // menu button since 1.18.1, and the Grid menu sits next to snap (1.19.0).
    await annotatedShot(
      "toolbar-left",
      [
        { selector: ".lt-view-mode-menu-button", n: 1, badge: "below", pad: 1 },
        { selector: tour("toolbar-snap"), n: 2, badge: "below", pad: 1 },
        { selector: ".lt-grid-menu > button", n: 3, badge: "below", pad: 1 },
        { selector: ".lt-timeline-controls > button:nth-of-type(2)", n: 4, badge: "below", pad: 1 },
        { selector: tour("toolbar-vamp"), n: 5 },
        { selector: tour("toolbar-marker-jump"), n: 6 },
      ],
      { crop: { marks: 16 } },
    );
    await annotatedShot(
      "toolbar-right",
      [
        { selector: tour("toolbar-song-jump"), n: 7 },
        { selector: tour("toolbar-master"), n: 8 },
        { selector: tour("toolbar-transpose"), n: 9 },
        { selector: tour("toolbar-warp"), n: 10 },
        { selector: `button[aria-label="${L("Cancelar salto")}"]`, n: 11 },
      ],
      { crop: { marks: 16 } },
    );

    await toolbarPanelShot("toolbar-vamp", "toolbar-vamp-panel");
    await toolbarPanelShot("toolbar-marker-jump", "toolbar-marker-jump-panel");
    await toolbarPanelShot("toolbar-song-jump", "toolbar-song-jump-panel");

    // Master, transpose and warp only show their controls for a selected song.
    await (await $(".lt-region-hotspot")).click();
    await browser.pause(500);
    await toolbarPanelShot("toolbar-master", "toolbar-master-panel");
    await toolbarPanelShot("toolbar-transpose", "toolbar-transpose-panel");
    await toolbarPanelShot("toolbar-warp", "toolbar-warp-panel");
  });

  it("ruler and track headers", async () => {
    // Open the first song's folder so the shots show real stems, not a block.
    const toggle = await $(".lt-track-header.is-folder .lt-folder-toggle");
    if (await toggle.isExisting()) {
      await toggle.click();
      await browser.pause(2500);
    }

    await annotatedShot(
      "ruler",
      [
        { selector: ".lt-region-hotspot", n: 1, nth: 1 },
        { selector: ".lt-marker-hotspot", n: 2, text: "Última" },
        { selector: ".lt-marker-hotspot", n: 3, text: "Coro" },
        { selector: ".lt-tempo-hotspot:not(.lt-time-signature-hotspot)", n: 4 },
      ],
      { crop: { marks: 24 } },
    );

    const track = await tag(
      ".lt-track-header:not(.is-folder):not(.is-automation):not(.lt-midi-track-header)",
      "track",
    );
    await annotatedShot(
      "track-header",
      [
        { selector: `${track} .lt-track-title-row strong`, n: 1, badge: "above", noBox: true },
        { selector: `${track} .lt-track-toggle-mute`, n: 2, badge: "above", noBox: true },
        { selector: `${track} .lt-track-toggle-solo`, n: 3, badge: "above", noBox: true },
        { selector: `${track} .lt-track-volume`, n: 4, badge: "above", noBox: true },
        { selector: `${track} .lt-track-audio-to`, n: 5, badge: "above", noBox: true },
        { selector: `${track} .lt-track-toggle-transpose`, n: 6, badge: "below", noBox: true },
        { selector: `${track} .lt-track-pan`, n: 7, badge: "below", noBox: true },
        { selector: `${track} .lt-track-meter`, n: 8, badge: "below", noBox: true },
      ],
      { style: "spotlight", crop: { selector: track, margin: 36 } },
    );

    const folder = await tag(".lt-track-header.is-folder", "folder");
    await annotatedShot(
      "folder-header",
      [
        { selector: `${folder} .lt-folder-toggle`, n: 1, pad: 2 },
        { selector: `${folder} .lt-track-audio-to`, n: 2, badge: "above" },
      ],
      { crop: { selector: folder, margin: 36 } },
    );
  });

  it("context menus", async () => {
    await rightClick(".lt-region-hotspot", { fx: 0.3 });
    await menuShot("menu-song", ".lt-region-hotspot");

    await rightClick(".lt-marker-hotspot");
    await menuShot("menu-marker", ".lt-marker-hotspot");

    await rightClick(".lt-tempo-hotspot:not(.lt-time-signature-hotspot)");
    await menuShot("menu-tempo", ".lt-tempo-hotspot:not(.lt-time-signature-hotspot)");

    // Empty ruler past the last song.
    const ruler = await rectOf(tour("timeline-ruler"));
    if (ruler) {
      await rightClickAt(ruler.x + ruler.w - 60, ruler.y + ruler.h * 0.5);
      await menuShot("menu-ruler", null);
    }

    const track = await tag(
      ".lt-track-header:not(.is-folder):not(.is-automation):not(.lt-midi-track-header)",
      "track",
    );
    await rightClick(`${track} .lt-track-title-row`);
    await menuShot("menu-track", track);


    // A clip lives on the canvas: aim at its track row, inside its song.
    const row = await rectOf(track);
    const song = await rectOf(".lt-region-hotspot");
    if (row && song) {
      await rightClickAt(song.x + Math.min(160, song.w / 2), row.y + row.h / 2);
      await menuShot("menu-clip", null);
    }

    await rightClick(".lt-track-header.is-automation");
    await menuShot("menu-automation", ".lt-track-header.is-automation");
  });

  it("side nav, library, remote, tutorial", async () => {
    await ensureSession();
    await AppPage.resetShell();
    await annotatedShot(
      "side-nav",
      [
        { selector: tour("side-nav-library"), n: 1, badge: "corner" },
        { selector: tour("side-nav-remote"), n: 2, badge: "corner" },
        { selector: tour("side-nav-settings"), n: 3, badge: "corner" },
        { selector: tour("side-nav-help"), n: 4, badge: "corner" },
      ],
      { crop: { x: 0, y: 100, w: 260, h: 380 } },
    );

    await AppPage.openLibrary();
    await browser.pause(1200);
    await annotatedShot(
      "library-panel",
      [
        { selector: tour("library-new-folder"), n: 1 },
        { selector: tour("library-import"), n: 2 },
        { selector: ".lt-library-folder-group, .lt-library-root-group", n: 3, nth: 0 },
        { selector: ".lt-library-asset-list [aria-label]", n: 4, nth: 0 },
      ],
      { crop: { marks: 30 } },
    );
    await rightClick(".lt-library-asset-list [aria-label]");
    await menuShot("menu-library-asset", ".lt-library-asset-list [aria-label]");
    await rightClick(".lt-library-folder-group, .lt-library-root-group", { fy: 0.05 });
    await menuShot("menu-library-folder", null);
    await AppPage.resetShell();

    await (await $(tour("side-nav-remote"))).click();
    await browser.pause(1500);
    // The URLs carry this PC's LAN address and host name.
    await runInPage(() => {
      document
        // The QR encodes the same address and host name.
        .querySelectorAll<HTMLElement>('[aria-labelledby="lt-remote-modal-title"] a, [aria-labelledby="lt-remote-modal-title"] svg, [aria-labelledby="lt-remote-modal-title"] canvas, [aria-labelledby="lt-remote-modal-title"] img')
        .forEach((el) => {
          el.style.filter = el.tagName === "A" ? "blur(5px)" : "blur(9px)";
        });
    });
    await shot("remote-modal", { selector: '[aria-labelledby="lt-remote-modal-title"]', margin: 16 });
    await browser.keys(["Escape"]);
    await browser.pause(500);
    await AppPage.resetShell();

    await (await $(`${tour("side-nav-help")} button, ${tour("side-nav-help")}`)).click();
    await browser.pause(700);
    await annotatedShot("tutorial-menu", [{ selector: ".lt-tour-menu", pad: 2 }], {
      style: "spotlight",
      crop: { marks: 40 },
    });
    await browser.keys(["Escape"]);
    await AppPage.resetShell();
  });

  it("settings tabs", async () => {
    await ensureSession();
    await AppPage.openSettings();
    const tabs = [
      "general", "timeline", "playback", "editing", "storage", "audio",
      "midi", "midiLearn", "video", "shortcuts", "system", "diagnostics",
    ];
    // The overview numbers the sidebar's top rows: the General and MIDI
    // groups (folded) and the standalone tabs.
    const topRows = [
      "#lt-settings-group-general", "#lt-settings-tab-audio", "#lt-settings-group-midi",
      "#lt-settings-tab-video", "#lt-settings-tab-lyrics", "#lt-settings-tab-redundancy", "#lt-settings-tab-shortcuts",
      "#lt-settings-tab-diagnostics",
    ];
    await annotatedShot(
      "settings-overview",
      [
        ...topRows.map((selector, i) => ({ selector, n: i + 1, pad: 1 })),
        { selector: ".lt-settings-modal-close", n: topRows.length + 1, pad: 2 },
      ],
      { crop: { selector: ".lt-settings-modal", margin: 12 } },
    );
    for (const id of tabs) {
      const tab = await AppPage.settingsTab(id);
      if (!(await tab.isExisting())) {
        console.log(`[guideshots] SKIPPED settings-${id}: no tab`);
        continue;
      }
      await tab.click();
      await browser.pause(900);
      // The audio-cache path shows the real Windows account name.
      await runInPage(() => {
        document.querySelectorAll<HTMLInputElement>(".lt-settings-tab-panels input").forEach((el) => {
          if (/[A-Za-z]:[\\/]|\/Users\//.test(el.value)) el.style.filter = "blur(5px)";
        });
      });
      // Long tabs: one capture per screenful of the panel, scrolling the
      // panel itself; a tab that fits is captured once.
      const { pages, overflow, innerHeight } = await runInPage(() => {
        const scroller = document.querySelector(".lt-settings-tab-panels");
        if (!scroller) return { pages: 1, overflow: 0, innerHeight: window.innerHeight };
        scroller.scrollTop = 0;
        const overflow = scroller.scrollHeight - scroller.clientHeight;
        const pages = overflow <= 8 ? 1 : Math.min(5, 1 + Math.ceil(overflow / (scroller.clientHeight - 80)));
        return { pages, overflow, innerHeight: window.innerHeight };
      });
      // A tab only a little taller than the panel would come out as two
      // near-identical pages: lengthen the emulated viewport, let the panel
      // and the modal grow to fit it, and shoot it once.
      if (pages > 1 && overflow <= 200) {
        await withTallViewport(innerHeight + overflow + 60, async () => {
          await runInPage((extra: number) => {
            const scroller = document.querySelector<HTMLElement>(".lt-settings-tab-panels");
            const modal = document.querySelector<HTMLElement>(".lt-settings-modal");
            if (!scroller || !modal) return;
            const grow = (el: HTMLElement) => {
              const h = el.getBoundingClientRect().height;
              el.dataset.ltShotStyle = el.getAttribute("style") ?? "";
              el.style.maxHeight = "none";
              el.style.height = `${h + extra}px`;
            };
            grow(modal);
            grow(scroller);
          }, overflow + 4);
          await shot(`settings-${id}`, { selector: ".lt-settings-tab-panels", margin: 4 });
          await runInPage(() => {
            document.querySelectorAll<HTMLElement>("[data-lt-shot-style]").forEach((el) => {
              el.setAttribute("style", el.dataset.ltShotStyle ?? "");
              delete el.dataset.ltShotStyle;
            });
          });
        });
        continue;
      }
      // Lists (shortcuts, MIDI Learn) only need their first screen: the page
      // explains how they work, not every row. The filename keeps its "-1".
      const pagesToShoot = ["shortcuts", "midiLearn"].includes(id) ? 1 : pages;
      for (let page = 0; page < pagesToShoot; page++) {
        await runInPage((p: number) => {
          const scroller = document.querySelector(".lt-settings-tab-panels");
          if (scroller) scroller.scrollTop = p * (scroller.clientHeight - 80);
        }, page);
        await browser.pause(400);
        await shot(`settings-${id}${pages > 1 ? `-${page + 1}` : ""}`, {
          selector: ".lt-settings-tab-panels",
          margin: 4,
        });
      }
    }
    await browser.keys(["Escape"]);
    await AppPage.resetShell();
  });

  it("clips: library", async () => {
    await ensureSession();
    await AppPage.resetShell();
    await AppPage.openLibrary();
    await browser.pause(1200);
    const panel = await rectOf(".lt-library-panel");
    if (!panel) throw new Error("no library panel");

    // 1) Create a folder and move two audios into it.
    const rec = new Recorder(cdp, "library-folder", { x: panel.x, y: panel.y, w: panel.w + 40, h: 720 }, outDir, {
      x: panel.x + panel.w * 0.7,
      y: panel.y + 300,
    });
    await rec.hold(0.5);
    const root = await tag(".lt-library-root-group > :first-child", "root-head");
    await rec.rightClick(root);
    await rec.click(await tagByText(".lt-context-menu button", L("Crear carpeta"), "menu-item"));
    await (await $("#lt-dialog-input")).waitForDisplayed({ timeout: 5000 });
    await rec.type("Ensayo");
    await rec.hold(0.4);
    await rec.key("Enter", 900);
    const folderHead = await tagByText(".lt-library-folder-group > :first-child", "Ensayo", "folder-head");
    await rec.dragTo(folderHead, 1100, {
      from: await tagByText(".lt-library-asset-list [aria-label]", "Drums.mp3", "asset-a"),
    });
    await rec.hold(0.3);
    await rec.dragTo(folderHead, 1100, {
      from: await tagByText(".lt-library-asset-list [aria-label]", "Keys.mp3", "asset-b"),
    });
    await rec.hold(1.5);
    // The clip is only worth publishing if the move really happened.
    const inFolder = await runInPage(() => {
      const head = document.querySelector('[data-guide="folder-head"]');
      return head?.closest(".lt-library-folder-group")?.querySelectorAll(".lt-library-asset-list [aria-label]").length ?? 0;
    });
    if (inFolder !== 2) throw new Error(`library-folder: expected 2 assets in Ensayo, found ${inFolder}`);
    await rec.encode();

    // 2) Drag a whole folder to the timeline: it becomes a song.
    // Zoom out until the end of the last song and empty space are in view.
    // zoomLevel multiplies 18 px/s; the minimum fits the whole session with
    // empty timeline after the last song.
    const lanes = await rectOf(".lt-track-layers");
    if (!lanes) throw new Error("no lanes");
    // Ask for less than the minimum: the app clamps to its own floor, which
    // depends on the session length and the window width.
    await setTimelineView({ zoomLevel: 0.01, cameraX: 0 });
    await browser.pause(800);
    // Drop right after the last song as it is drawn NOW: the app clamps the
    // scroll when everything fits, so a computed position can be wrong.
    const lastRight = await runInPage(() =>
      Math.max(
        ...Array.from(document.querySelectorAll(".lt-region-hotspot")).map((el) => el.getBoundingClientRect().right),
      ),
    );
    if (lastRight > lanes.x + lanes.w - 60) {
      throw new Error(`library-folder-to-song: no empty timeline after the last song (ends at ${lastRight}, lanes end ${lanes.x + lanes.w})`);
    }
    const dropX = Math.min(lanes.x + lanes.w - 30, lastRight + 14);
    console.log(`[guideshots] folder drop at x=${dropX} (last song ends at ${lastRight}, lanes end ${lanes.x + lanes.w})`);
    const vp = await viewport();
    const songsBefore = (await AppPage.songView())?.regions.length ?? 0;
    const rec2 = new Recorder(cdp, "library-folder-to-song", { x: 0, y: 0, w: vp.w, h: vp.h }, outDir, {
      x: panel.x + panel.w * 0.6,
      y: 700,
    });
    await rec2.hold(0.5);
    await rec2.dragTo({ x: dropX, y: lanes.y + 220 }, 1600, {
      from: await tagByText(".lt-library-folder-group > :first-child", "Eres Todo", "folder-src"),
    });
    await rec2.hold(2.2);
    const songsAfter = (await AppPage.songView())?.regions.length ?? 0;
    if (songsAfter !== songsBefore + 1) {
      throw new Error(`library-folder-to-song: songs ${songsBefore} -> ${songsAfter}, no song was created`);
    }
    await rec2.encode();
    await AppPage.resetShell();
  });

  it("clips: markers", async () => {
    await ensureSession();
    await setTimelineView({ zoomLevel: 1, cameraX: 0 });
    const ruler = await rectOf(tour("timeline-ruler"));
    if (!ruler) throw new Error("no ruler");
    const rec = new Recorder(cdp, "marker-create", { x: ruler.x, y: ruler.y - 40, w: 900, h: 560 }, outDir);
    await rec.hold(0.5);
    // Empty spot of the bars row, inside the first song.
    await rec.rightClick({ x: ruler.x + 330, y: ruler.y + 40 });
    await rec.click(await tagByText(".lt-context-menu button", L("Crear Marca"), "menu-item"));
    await rec.hold(0.6);
    // The kind menu opens on two groups: Secciones / Avisos.
    await rec.click(await tagByText(".lt-context-menu button", L("Secciones"), "menu-group"));
    await rec.hold(0.4);
    await rec.click(await tagByExactText(".lt-context-menu button", L("Coro"), "menu-kind"));
    await rec.hold(0.6);
    await annotatedShot("marker-kind-menu", [{ selector: ".lt-context-menu", pad: 2 }], {
      style: "spotlight",
      crop: { marks: 40 },
    });
    await rec.click(await tagByText(".lt-context-menu button", "2", "menu-variant"));
    await rec.hold(2);
    await rec.encode();

    // Section <-> cue: drag a section flag up into the cue row.
    const coro = await tagByText(".lt-marker-hotspot", `${L("Coro")} 2`, "coro");
    const cueRow = await rectOf(await tagByText(".lt-marker-hotspot", "Entra", "cue-row"));
    const coroBox = await rectOf(coro);
    if (!coroBox || !cueRow) throw new Error("no markers");
    const rec2 = new Recorder(cdp, "marker-lane-drag", { x: ruler.x, y: ruler.y - 20, w: 900, h: 260 }, outDir);
    await rec2.hold(0.6);
    await rec2.dragTo(
      { x: coroBox.x + coroBox.w / 2, y: cueRow.y + cueRow.h / 2 },
      900,
      { from: coro },
    );
    await rec2.hold(1.2);
    await rec2.dragTo(
      { x: coroBox.x + coroBox.w / 2, y: coroBox.y + coroBox.h / 2 },
      900,
      { from: { x: coroBox.x + coroBox.w / 2, y: cueRow.y + cueRow.h / 2 } },
    );
    await rec2.hold(1.5);
    await rec2.encode();
  });

  it("clips: songs", async () => {
    await ensureSession();
    await AppPage.resetShell();
    // Close enough to read the song bar; the end of the last song sits about
    // 400px into the lanes, with empty timeline after it.
    const ruler = await rectOf(tour("timeline-ruler"));
    if (!ruler) throw new Error("no ruler");
    const zoom = 0.25;
    const lastEndSeconds = Math.max(...((await AppPage.songView())?.regions ?? []).map((r) => r.endSeconds));
    await setTimelineView({ zoomLevel: zoom });
    await browser.pause(800);
    await setTimelineView({ cameraX: Math.max(0, lastEndSeconds * zoom * 18 - 400) });
    const lastRight = await runInPage(() =>
      Math.max(...Array.from(document.querySelectorAll(".lt-region-hotspot")).map((el) => el.getBoundingClientRect().right)),
    );
    const regionsOf = async () => (await AppPage.songView())?.regions ?? [];
    const before = await regionsOf();
    const clip = { x: Math.max(0, lastRight - 420), y: ruler.y - 10, w: 1100, h: 380 };

    // 1) Draw a range on the empty ruler and turn it into a song.
    const rowY = ruler.y + 30; // bars row, clear of the marker lanes
    const rec = new Recorder(cdp, "song-from-range", clip, outDir, { x: lastRight - 120, y: ruler.y + 200 });
    await rec.hold(0.5);
    await rec.dragTo({ x: lastRight + 300, y: rowY }, 1000, { from: { x: lastRight + 40, y: rowY } });
    await rec.hold(0.5);
    await rec.rightClick({ x: lastRight + 170, y: rowY });
    await rec.click(await tagByText(".lt-context-menu button", L("Crear Cancion desde"), "menu-item"));
    await rec.hold(1.5);
    const afterCreate = await regionsOf();
    if (afterCreate.length !== before.length + 1) throw new Error("song-from-range: no song created");
    await rec.encode();

    const newest = [...afterCreate].sort((a, b) => b.startSeconds - a.startSeconds)[0];
    // The newest song is the rightmost bar. Select it: its resize handles
    // only respond on the selected song.
    await runInPage(() => {
      const bars = Array.from(document.querySelectorAll(".lt-region-hotspot"));
      bars.forEach((el) => el.removeAttribute("data-guide"));
      const last = bars.sort((l, r) => r.getBoundingClientRect().left - l.getBoundingClientRect().left)[0];
      last?.setAttribute("data-guide", "new-song");
    });
    const songBar = '[data-guide="new-song"]';
    const handle = `${songBar} .lt-region-resize-handle.is-end`;
    // 2) Stretch its end.
    const rec2 = new Recorder(cdp, "song-resize", clip, outDir, { x: lastRight + 100, y: ruler.y + 200 });
    await rec2.hold(0.4);
    const h = await rectOf(handle);
    if (!h) throw new Error("no handle");
    await rec2.dragToCdp({ x: h.x + h.w / 2 + 180, y: h.y + h.h / 2 }, 900, { from: handle });
    await rec2.hold(1.2);
    const resized = (await regionsOf()).find((r) => r.id === newest.id);
    if (!resized || resized.endSeconds <= newest.endSeconds) {
      const hit = await runInPage((x: number, y: number) => { const e = document.elementFromPoint(x, y); return e ? `${e.tagName}.${e.className}` : "none"; }, h.x + h.w / 2, h.y + h.h / 2);
      throw new Error(`song-resize: end did not move (handle ${JSON.stringify(h)}, hit ${hit}, ${newest.name} ${newest.endSeconds} -> ${resized?.endSeconds})`);
    }
    await rec2.encode();

    // 3) Move it along the timeline.
    const bar = await rectOf(songBar);
    if (!bar) throw new Error("no song bar");
    const rec3 = new Recorder(cdp, "song-move", clip, outDir, { x: bar.x + bar.w / 2, y: ruler.y + 200 });
    await rec3.hold(0.4);
    await rec3.dragTo({ x: bar.x + bar.w * 0.35 + 120, y: bar.y + bar.h / 2 }, 900, {
      from: { x: bar.x + bar.w * 0.35, y: bar.y + bar.h / 2 },
    });
    await rec3.hold(1.2);
    const moved = (await regionsOf()).find((r) => r.id === newest.id);
    if (!moved || moved.startSeconds <= newest.startSeconds) throw new Error("song-move: song did not move");
    await rec3.encode();
  });

  it("clips: clips and tracks", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const view = async () => (await AppPage.songView())!;
    /** data-guide=<tag> on the track header whose name is exactly `name`. */
    const headerOf = async (name: string, tagName: string) => {
      const ok = await runInPage(
        (n: string, t: string) => {
          document.querySelectorAll(`[data-guide="${t}"]`).forEach((el) => el.removeAttribute("data-guide"));
          const header = Array.from(document.querySelectorAll(".lt-track-header")).find(
            (h) => (h.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim() === n,
          );
          header?.setAttribute("data-guide", t);
          return Boolean(header);
        },
        name,
        tagName,
      );
      if (!ok) throw new Error(`no track header "${name}"`);
      return `[data-guide="${tagName}"]`;
    };

    // Frame the second song ("Único Dios", whose only audio is the Batería
    // clip) large enough to read.
    const song = (await view()).regions.find((r) => r.name === "Único Dios");
    if (!song) throw new Error("no Único Dios");
    await setTimelineView({ zoomLevel: 0.25 });
    await browser.pause(800);
    await setTimelineView({ cameraX: Math.max(0, song.startSeconds * 0.25 * 18 - 120) });
    const lanes = await rectOf(".lt-track-layers");
    const ruler = await rectOf(tour("timeline-ruler"));
    if (!lanes || !ruler) throw new Error("no lanes");
    const xAt = (seconds: number) => lanes.x + seconds * 0.25 * 18 - Math.max(0, song.startSeconds * 0.25 * 18 - 120);
    const bateria = await rectOf(await headerOf("Batería", "bateria"));
    const drums = await rectOf(await headerOf("Drums", "drums"));
    if (!bateria || !drums) throw new Error("no rows");
    const clip = { x: lanes.x - 260, y: ruler.y - 10, w: 1100, h: Math.min(drums.y + drums.h + 20, 1000) - ruler.y + 10 };

    // 1) Split a clip at the cursor.
    const mid = song.startSeconds + (song.endSeconds - song.startSeconds) / 2;
    const clipsBefore = (await view()).clips.length;
    const rec = new Recorder(cdp, "clip-split", clip, outDir, { x: xAt(mid) + 120, y: bateria.y - 40 });
    await rec.hold(0.4);
    await rec.clickAt({ x: xAt(mid), y: ruler.y + 30 });
    await rec.clickAt({ x: xAt(mid - 20), y: bateria.y + bateria.h / 2 });
    await rec.hold(0.4);
    await rec.key("s", 900);
    await rec.hold(1.2);
    if ((await view()).clips.length !== clipsBefore + 1) throw new Error("clip-split: clip was not split");
    await rec.encode();

    // 2) Move a clip to the track right above. A vertical clip drag stops at
    // the first folder row it meets, so the target must be adjacent: open
    // "Dios es Real" and use its last child, which sits on top of Batería.
    void drums;
    const folderToggle = await runInPage(() => {
      const header = Array.from(document.querySelectorAll(".lt-track-header.is-folder")).find(
        (h) => (h.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim() === "Dios es Real",
      );
      const toggle = header?.querySelector(".lt-folder-toggle") as HTMLElement | null;
      if (!toggle) return false;
      if (toggle.textContent?.trim() === "+") toggle.click();
      return true;
    });
    if (!folderToggle) throw new Error("no Dios es Real folder");
    await browser.pause(1500);
    const tracksNow = (await view()).tracks;
    const bateriaIdx = tracksNow.findIndex((t) => t.name === "Batería");
    const above = tracksNow[bateriaIdx - 1];
    if (!above || above.kind === "folder") throw new Error("no audio track right above Batería");
    const bateriaId = tracksNow[bateriaIdx].id;
    const left = (await view()).clips
      .filter((c) => c.trackId === bateriaId)
      .sort((a2, b2) => a2.timelineStartSeconds - b2.timelineStartSeconds)[0];
    // Opening the folder pushes Batería down, past the bottom of a 1009px
    // window: bring it back into view before measuring it.
    await runInPage(() => document.querySelector('[data-guide="bateria"]')?.scrollIntoView({ block: "center" }));
    await browser.pause(600);
    const bRow = await rectOf(await headerOf("Batería", "bateria"));
    if (!left || !bRow) throw new Error("no clip to move");
    const upRow = { y: bRow.y - bRow.h / 2 };
    const clip2 = { x: clip.x, y: Math.max(0, bRow.y - 260), w: clip.w, h: 420 };
    const rec2 = new Recorder(cdp, "clip-to-track", clip2, outDir, { x: xAt(left.timelineStartSeconds + 40), y: bRow.y + 120 });
    await rec2.hold(0.4);
    const grab = { x: xAt(left.timelineStartSeconds + 15), y: bRow.y + bRow.h / 2 };
    await rec2.dragTo({ x: grab.x, y: upRow.y }, 1000, { from: grab });
    await rec2.hold(1.2);
    const after = (await view()).clips.find((c) => c.id === left.id);
    if (after?.trackId !== above.id) {
      const hit = await runInPage((x: number, y: number) => { const e = document.elementFromPoint(x, y); return e ? `${e.tagName}.${e.className}` : "none"; }, grab.x, grab.y);
      throw new Error(`clip-to-track: clip stayed on ${after?.trackId} (target ${above.name}, grab ${JSON.stringify(grab)} hit ${hit}, up ${upRow.y}, row ${JSON.stringify(bRow)})`);
    }
    await rec2.encode();

    // 3) Reorder: drag "Drums" above the folder right on top of it.
    const names = async () => (await view()).tracks.map((t) => t.name);
    const orderBefore = await names();
    const drumsHead = await rectOf(await headerOf("Drums", "drums"));
    const folderAbove = await rectOf(await headerOf("Único Dios", "unico"));
    if (!drumsHead || !folderAbove) throw new Error("no headers to reorder");
    const rec3 = new Recorder(
      cdp,
      "track-reorder",
      { x: 80, y: Math.max(0, folderAbove.y - 200), w: 900, h: 420 },
      outDir,
      { x: drumsHead.x + 180, y: drumsHead.y + 120 },
    );
    await rec3.hold(0.4);
    const from = { x: drumsHead.x + 70, y: drumsHead.y + 12 };
    await rec3.dragTo({ x: from.x, y: folderAbove.y + 4 }, 1100, { from });
    await rec3.hold(1.2);
    const orderAfter = await names();
    if (orderAfter.join("|") === orderBefore.join("|")) throw new Error("track-reorder: order did not change");
    await rec3.encode();
  });

  it("clips: tempo", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const view = async () => (await AppPage.songView())!;
    const song = songOrFallback((await view()).regions, "Único Dios", 1);
    await setTimelineView({ zoomLevel: 0.25 });
    await browser.pause(800);
    const cam = Math.max(0, song.startSeconds * 0.25 * 18 - 120);
    await setTimelineView({ cameraX: cam });
    const lanes = await rectOf(".lt-track-layers");
    const ruler = await rectOf(tour("timeline-ruler"));
    if (!lanes || !ruler) throw new Error("no ruler");
    const xAt = (seconds: number) => lanes.x + seconds * 0.25 * 18 - cam;
    const clip = { x: lanes.x - 40, y: ruler.y - 10, w: 1000, h: 300 };
    const at = song.startSeconds + (song.endSeconds - song.startSeconds) * 0.45;
    const replaceDialogValue = async (rec: Recorder, value: string) => {
      await (await $("#lt-dialog-input")).waitForDisplayed({ timeout: 5000 });
      await browser.keys(["Control", "a"]);
      await browser.keys(["Control"]);
      await rec.type(value);
      await rec.hold(0.4);
      await rec.key("Enter", 900);
    };

    const tempoBefore = (await view()).tempoMarkers.length;
    const rec = new Recorder(cdp, "tempo-change", clip, outDir, { x: xAt(at) + 160, y: ruler.y + 200 });
    await rec.hold(0.4);
    await rec.rightClick({ x: xAt(at), y: ruler.y + 30 });
    await rec.click(await tagByText(".lt-context-menu button", L("Tempo del clic y la rejilla desde aquí"), "menu-item"));
    await replaceDialogValue(rec, "132");
    await rec.hold(1.4);
    if ((await view()).tempoMarkers.length !== tempoBefore + 1) throw new Error("tempo-change: no tempo marker created");
    await rec.encode();

    const sigBefore = (await view()).timeSignatureMarkers.length;
    // A fixed distance after the tempo change, so it stays inside the clip
    // whatever the song's length.
    const at2 = Math.min(song.endSeconds - 1, at + 160 / (0.25 * 18));
    const rec2 = new Recorder(cdp, "time-signature-change", clip, outDir, { x: xAt(at2) + 160, y: ruler.y + 200 });
    await rec2.hold(0.4);
    await rec2.rightClick({ x: xAt(at2), y: ruler.y + 30 });
    await rec2.click(await tagByText(".lt-context-menu button", L("Crear marca de comp"), "menu-item"));
    await replaceDialogValue(rec2, "6/8");
    await rec2.hold(1.4);
    if ((await view()).timeSignatureMarkers.length !== sigBefore + 1) {
      throw new Error("time-signature-change: no time signature marker created");
    }
    await rec2.encode();
  });

  it("clips: pitch and warp", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const view = async () => (await AppPage.songView())!;
    const regionNamed = async (name: string) => (await view()).regions.find((r) => r.name === name)!;
    // Each block frames the timeline itself: the previous one may have left
    // the camera scrolled away from what this one needs.
    await setTimelineView({ zoomLevel: 0.0625 });
    await browser.pause(800);
    await setTimelineView({ cameraX: 0 });
    const voy = songOrFallback((await view()).regions, "Voy Cantando", 0).name;
    const before = await regionNamed(voy);
    const toolbar = await rectOf(".lt-timeline-topline");
    const ruler = await rectOf(tour("timeline-ruler"));
    const vp = await viewport();
    if (!toolbar || !ruler) throw new Error("no toolbar");
    const lastRight = await runInPage(() =>
      Math.max(...Array.from(document.querySelectorAll(".lt-region-hotspot")).map((el) => el.getBoundingClientRect().right)),
    );
    // From the toolbar down to the first lanes, and only as wide as the songs:
    // full width shrinks the change out of sight at column size.
    const clipLeft = Math.max(0, ruler.x - 20);
    const clip = {
      x: clipLeft,
      y: toolbar.y - 6,
      w: Math.min(vp.w - clipLeft, lastRight + 160 - clipLeft),
      h: ruler.y + ruler.h + 60 - toolbar.y,
    };
    const bar = await runInPage((name: string) => {
      const bars = Array.from(document.querySelectorAll(".lt-region-hotspot"));
      bars.forEach((el) => el.removeAttribute("data-guide"));
      const target = bars.find((el) => (el.textContent ?? "").includes(name));
      target?.setAttribute("data-guide", "voy");
      return Boolean(target);
    }, voy);
    if (!bar) throw new Error(`no ${voy} bar`);

    // +2 semitones: warp turns on by itself (1.19.0 dropped the manual
    // switch), so the key goes up and the song keeps its length.
    const rec = new Recorder(cdp, "transpose", clip, outDir, { x: vp.w * 0.6, y: ruler.y + 120 });
    await rec.hold(0.5);
    await rec.click('[data-guide="voy"]');
    await rec.click(`${tour("toolbar-transpose")} .lt-control-popover-trigger`);
    const up = `button[aria-label="${L("Subir un semitono la region seleccionada")}"]`;
    await rec.click(up, 900);
    await rec.click(up, 1200);
    await rec.hold(1.6);
    const afterPitch = await regionNamed(voy);
    if (afterPitch.transposeSemitones !== 2) throw new Error(`transpose: semitones ${afterPitch.transposeSemitones}`);
    const sameLength =
      Math.abs(afterPitch.endSeconds - afterPitch.startSeconds - (before.endSeconds - before.startSeconds)) < 1;
    if (!sameLength) throw new Error("transpose: song length changed (warp did not turn on)");
    await rec.encode();
    await closeToolbarGroup("toolbar-transpose");
  });

  it("popovers and routing", async () => {
    await ensureSession();
    await AppPage.resetShell();

    await popoverShots("topbar-metronome", "metronome-popover");
    await popoverShots("topbar-voice-guide", "voice-guide-popover");
    await popoverShots("topbar-pads", "pads-popover");

    // The pad manager (official packs + the user's own pads).
    const padToggle = await $(`${tour("topbar-pads")} > button:nth-of-type(1)`);
    const padWasOn = ((await padToggle.getAttribute("class")) ?? "").includes("is-active");
    if (!padWasOn) {
      await padToggle.click();
      await browser.pause(1200);
    }
    await (await $(`${tour("topbar-pads")} > button:nth-of-type(2)`)).click();
    await browser.pause(700);
    await (await $(await tagByText(".lt-pads-popover button", L("Gestor de pads"), "pad-manager"))).click();
    await browser.pause(1200);
    await shot("pad-manager", { selector: '.lt-modal-backdrop [role="dialog"], .lt-modal-backdrop section', margin: 12 });
    await browser.keys(["Escape"]);
    await browser.pause(500);
    await browser.keys(["Escape"]);
    if (!padWasOn) {
      await padToggle.click();
      await browser.pause(600);
    }

    // A track's output selector, open.
    // A track inside a folder: the case that also offers "Heredado (Carpeta)".
    await runInPage(() => {
      const header = Array.from(document.querySelectorAll(".lt-track-header.is-folder")).find(
        (h) => (h.querySelector(".lt-track-title-row strong")?.textContent ?? "").trim() === "Dios es Real",
      );
      const toggleEl = header?.querySelector(".lt-folder-toggle") as HTMLElement | null;
      if (toggleEl && toggleEl.textContent?.trim() === "+") toggleEl.click();
    });
    await browser.pause(1500);
    const track = await tagByText(".lt-track-header:not(.is-folder):not(.is-automation)", "Keys", "track");
    await (await $(`${track} .lt-audio-route-trigger`)).click();
    await browser.pause(600);
    await annotatedShot(
      "track-route-list",
      [
        { selector: `${track} .lt-audio-route-trigger`, pad: 2, noBox: true },
        { selector: ".lt-audio-route-list", pad: 2 },
      ],
      { style: "spotlight", crop: { marks: 30 } },
    );
    await browser.keys(["Escape"]);
  });

  it("midi", async () => {
    await ensureSession();
    await ensureMidiAndCue();
    await AppPage.resetShell();
    await setTimelineView({ zoomLevel: 0.25 });
    await browser.pause(800);
    await setTimelineView({ cameraX: 0 });
    // The MIDI clip on "MIDI Luces": its editor, opened from its menu.
    await rightClick(".lt-track-lane.is-midi .lt-automation-hotspot");
    await menuShot("menu-midi-clip", ".lt-track-lane.is-midi .lt-automation-hotspot");
    await rightClick(".lt-track-lane.is-midi .lt-automation-hotspot");
    await (await $(await tagByText(".lt-context-menu button", L("Editar MIDI"), "menu-item"))).click();
    await browser.pause(900);
    await shot("midi-clip-editor", { selector: '[role="dialog"]', margin: 12 });
    // The MIDI editor does not close on Escape: use its own Cancel button.
    await (await $(await tagByText('[role="dialog"] button', L("Cancelar"), "dialog-cancel"))).click();
    await browser.pause(500);

    // The MIDI track's own menu and its routing window.
    // The MIDI track row, not the automation lane (which shares the header class).
    // Whatever MIDI track the session has ("MIDI Luces" when ensureMidiAndCue
    // created it).
    const midiName =
      ((await AppPage.songView()) as unknown as ShotsSong | null)?.tracks.find((t) => t.kind === "midi")?.name ??
      "MIDI Luces";
    const header = await tagByText(".lt-midi-track-header:not(.is-automation)", midiName, "midi-header");
    // Aim at the name text: the header's centre is the power button.
    const name = `${header} .lt-midi-header-text`;
    await rightClick(name, { fx: 0.3 });
    await menuShot("menu-midi-track", header);
    await rightClick(name, { fx: 0.3 });
    await (await $(await tagByText(".lt-context-menu button", L("Enrutado MIDI"), "menu-item"))).click();
    await browser.pause(800);
    await shot("midi-route", { selector: '[aria-labelledby="lt-midi-route-title"]', margin: 12 });
    await (await $(await tagByText('[aria-labelledby="lt-midi-route-title"] button', L("Cancelar"), "dialog-cancel"))).click();
  });

  it("automation", async () => {
    await ensureSession();
    await ensureMidiAndCue();
    await AppPage.resetShell();
    await setTimelineView({ zoomLevel: 0.25 });
    await browser.pause(800);
    await setTimelineView({ cameraX: 0 });
    // A cue of the session: a click opens its editor.
    const cue = ".lt-track-lane.is-automation .lt-automation-cue-hotspot, .lt-track-lane.is-automation button";
    await (await $(cue)).click();
    await browser.pause(900);
    await shot("automation-cue-editor", { selector: '.lt-modal-backdrop [role="dialog"], .lt-modal-backdrop section', margin: 12 });
    await (await $(await tagByText(".lt-modal-backdrop button", L("Cancelar"), "dialog-cancel"))).click();
    await browser.pause(500);

    await rightClick(cue);
    await menuShot("menu-automation-cue", cue);

    // Mix scenes, from the automation header's menu.
    await rightClick(".lt-track-header.is-automation", { fx: 0.4 });
    await (await $(await tagByText(".lt-context-menu button", L("Gestionar escenas"), "menu-item"))).click();
    await browser.pause(900);
    // An empty manager explains nothing: create one scene to show its editor.
    await (await $(await tagByText(".lt-modal-backdrop button", L("Nueva escena"), "new-scene"))).click();
    await browser.pause(900);
    await shot("mix-scenes", { selector: '.lt-modal-backdrop [role="dialog"], .lt-modal-backdrop section', margin: 12 });
    await (await $(await tagByText(".lt-modal-backdrop button", L("Cerrar"), "dialog-close"))).click();
    await browser.pause(400);
  });

  it("compact and live views", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const viewBtn = (n: number) => `${tour("view-mode-switcher")} button:nth-of-type(${n})`;

    await (await $(viewBtn(2))).click();
    await browser.pause(2000);
    const col = await tag(".lt-compact-song-column", "col0");
    await annotatedShot("compact-view", [
      { selector: `${col} .lt-song-reorder-handle`, n: 1, badge: "above", pad: 2 },
      { selector: `${col} .lt-compact-song-play`, n: 2, badge: "above", pad: 2 },
      { selector: `${col} .lt-compact-song-name`, n: 3, badge: "above" },
      { selector: `${col} .lt-compact-song-master, ${col} .lt-compact-song-fader`, n: 4, badge: "below" },
      { selector: `${col} .lt-compact-clip-entry`, n: 5 },
      { selector: ".lt-compact-column-resizer", n: 6, badge: "below", pad: 2 },
      { selector: ".lt-compact-view-add-song", n: 7 },
      { selector: ".lt-compact-view-import-song", n: 8 },
      { selector: ".lt-compact-mixer", n: 9, pad: 0 },
    ]);
    // The desktop mixer is always visible (the show/hide toggle is mobile only,
    // and ".lt-compact-mixer-toggle" also matches every strip's M/S buttons).
    const strip = await tag(".lt-compact-mixer-strip", "strip0");
    await annotatedShot(
      "compact-mixer",
      [
        { selector: `${strip} .lt-compact-mixer-strip-name`, n: 1, badge: "above" },
        { selector: `${strip} .lt-compact-mixer-strip-toggles`, n: 2, badge: "above" },
        { selector: `${strip} .lt-compact-mixer-pan`, n: 3 },
        { selector: `${strip} .lt-compact-mixer-fader`, n: 4 },
        { selector: `${strip} .lt-compact-mixer-audio-to`, n: 5, badge: "below" },
      ],
      { crop: { selector: ".lt-compact-mixer", margin: 12 } },
    );

    await (await $(viewBtn(3))).click();
    await browser.pause(2500);
    await annotatedShot("live-view", [
      // Since 1.14 the setlist is a strip in the header, not a column.
      { selector: ".lt-live-heading", n: 1, pad: 2 },
      { selector: ".lt-live-settings", n: 2, pad: 2 },
      { selector: ".lt-live-cue-panel", n: 3, pad: 2 },
      { selector: ".lt-live-region-buttons", n: 4, pad: 2 },
    ]);
    await (await $(viewBtn(1))).click();
    await browser.pause(1200);
  });

  // Novedades de 2026-10: biblioteca de carpetas, organizar por canción,
  // fades de canción, «Fade out y parar», vúmetros estéreo y las marcas
  // nuevas. Lanzar solo esto con --mochaOpts.grep "novedades".
  it("novedades: library, song fades, fade-out, meters and markers", async () => {
    await ensureSession();
    await AppPage.resetShell();

    // The folder library shows the places saved in the app settings — the
    // REAL ones of whoever runs this. Show only a folder of the session copy
    // and put the user's settings back at the end.
    const invoke = (cmd: string, args: Record<string, unknown> = {}) =>
      browser.executeAsync(
        (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
          const w = window as unknown as {
            __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> };
          };
          w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
        },
        cmd,
        args,
      );
    // The stored locale may not be the one this run shows (the frontend
    // reads it once, at load), and saving settings applies it: pin it.
    const original = (await invoke("get_settings")) as Record<string, unknown>;
    const locale = UI_LANG === "en" ? "en" : original.locale;
    try {
      await invoke("save_settings", {
        settings: { ...original, locale, libraryMode: "folders", libraryPlaces: [path.join(workDir, "audio")] },
      });
      await browser.pause(800);
      await AppPage.openLibrary();
      // «En esta sesión» is an accordion: open, it hides the disk folders.
      await (await $(".lt-folder-library-session-toggle")).click();
      await browser.pause(1200);
      const place = await tag(".lt-folder-library-place-toggle", "place0");
      await (await $(place)).click();
      await browser.pause(1200);
      await annotatedShot(
        "library-folders",
        [
          { selector: ".lt-folder-library-add", n: 1 },
          { selector: ".lt-folder-library-search", n: 2 },
          { selector: ".lt-folder-library-place > .lt-folder-library-row", n: 3, nth: 0 },
          { selector: ".lt-folder-library-session-toggle", n: 4 },
        ],
        { crop: { marks: 24 } },
      );
      await (await $(".lt-folder-library-session-toggle")).click();
      await browser.pause(600);
      // «Organizar por canción» only shows with unfiled audio, and the shots
      // session has every asset in a folder: take one out the way a user does
      // (this is the work copy).
      if (!(await rectOf(".lt-library-organize-button"))) {
        // Low in the panel the click would land past the window's edge.
        const asset = await tag(".lt-library-asset-list [aria-label]", "asset-to-root");
        await runInPage(() => document.querySelector("[data-guide=asset-to-root]")?.scrollIntoView({ block: "center" }));
        await browser.pause(400);
        await rightClick(asset);
        const toRoot = await tagByText(".lt-context-menu button", L("Mover a la ra"), "menu-root").catch(() => null);
        if (toRoot && (await (await $(toRoot)).isClickable().catch(() => false))) {
          await (await $(toRoot)).click();
          await browser.pause(1200);
        } else {
          await browser.keys(["Escape"]);
        }
      }
      if (await rectOf(".lt-library-organize-button")) {
        await runInPage(() =>
          document.querySelector(".lt-library-root-group > summary")?.scrollIntoView({ block: "center" }),
        );
        await browser.pause(500);
        await annotatedShot(
          "library-organize",
          [
            { selector: ".lt-library-root-group > summary", pad: 2 },
            { selector: ".lt-library-organize-button", n: 1, pad: 2 },
          ],
          { style: "spotlight", crop: { marks: 40 } },
        );
      } else {
        console.log("[guideshots] SKIPPED library-organize: no unfiled audio in the session");
      }
      await AppPage.resetShell();
    } finally {
      await invoke("save_settings", { settings: { ...original, locale } });
    }

    // Song fades: give the first song a fade in and out, then show its band
    // with the corner handles (they show on the selected song).
    const first = [...((await AppPage.songView())?.regions ?? [])].sort((a, b) => a.startSeconds - b.startSeconds)[0];
    if (!first) throw new Error("no song");
    const length = first.endSeconds - first.startSeconds;
    await invoke("update_song_region_fades", {
      regionId: first.id,
      // Long enough to read at the width of the docs column.
      fadeInSeconds: length / 5,
      fadeOutSeconds: length / 4,
    });
    await browser.pause(1500);
    await setTimelineView({ zoomLevel: Math.max(0.05, 1000 / (length * 18)), cameraX: first.startSeconds * (1000 / (length * 18)) * 18 });
    await browser.pause(800);
    const band = await tag(".lt-region-hotspot", "song0");
    await (await $(band)).click();
    await browser.pause(800);
    await annotatedShot(
      "song-fade-handles",
      [
        { selector: `${band} .lt-song-fade-handle.is-in`, n: 1, badge: "below", pad: 4 },
        { selector: `${band} .lt-song-fade-handle.is-out`, n: 2, badge: "below", pad: 4 },
      ],
      { crop: { selector: band, margin: 14 } },
    );
    await rightClick(band, { fx: 0.5 });
    await (await $(await tagByText(".lt-context-menu button", L("Fades de la canción"), "menu-fades"))).click();
    await browser.pause(500);
    await menuShot("menu-song-fades", band);

    // The stereo meters need playback: a minute into the first song, where
    // the band plays, and a track whose meter is really moving.
    await invoke("seek_transport", { positionSeconds: first.startSeconds + Math.min(60, length / 3) });
    await (await $(`.lt-transport-buttons button[aria-label="${L("Reproducir")}"]`)).click();
    await browser.pause(5000);
    await runInPage(() => {
      document.querySelectorAll("[data-guide=header0]").forEach((el) => el.removeAttribute("data-guide"));
      const live = Array.from(document.querySelectorAll<HTMLElement>(".lt-track-header")).find((header) => {
        const bars = Array.from(header.querySelectorAll<HTMLElement>(".lt-track-meter-bar"));
        return bars.length === 2 && bars.every((bar) => Number(bar.style.opacity || "0") > 0.5);
      });
      live?.setAttribute("data-guide", "header0");
    });
    const header = '[data-guide="header0"]';
    if (!(await rectOf(header))) throw new Error("no track meter moving");
    await annotatedShot(
      "track-meter-stereo",
      [{ selector: `${header} .lt-track-meter`, n: 1, pad: 3 }],
      { crop: { selector: header, margin: 12 } },
    );
    await (await $(`.lt-transport-buttons button[aria-label="${L("Detener")}"]`)).click();
    await browser.pause(800);

    // Marker kinds: the new sections (instrument solos) and cues (tempo).
    await setTimelineView({ zoomLevel: 1, cameraX: 0 });
    const ruler = await rectOf(tour("timeline-ruler"));
    if (!ruler) throw new Error("no ruler");
    for (const [group, name] of [
      [L("Secciones"), "marker-kinds-sections"],
      [L("Avisos"), "marker-kinds-cues"],
    ] as const) {
      await rightClickAt(ruler.x + 330, ruler.y + 40);
      await (await $(await tagByText(".lt-context-menu button", L("Crear Marca"), "menu-item"))).click();
      await browser.pause(600);
      await (await $(await tagByText(".lt-context-menu button", group, "menu-group"))).click();
      await browser.pause(600);
      await menuShot(name, null);
      await browser.keys(["Escape"]);
      await browser.pause(300);
    }
    await AppPage.resetShell();
  });

  it("export, render and cloud", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const clickItem = async (selector: string, text: string) => {
      await (await $(await tagByText(selector, text, "share-item"))).click();
      await browser.pause(1200);
    };
    const closeModal = async (modal: string) => {
      await (await $(await tagByText(`${modal} button`, L("Cancelar"), "share-cancel"))).click();
      await browser.pause(800);
    };

    // Song: export and render live in the song bar's menu.
    await rightClick(".lt-region-hotspot", { fx: 0.3 });
    await clickItem(".lt-context-menu button", L("Exportar Cancion"));
    const songModal = '[aria-labelledby="lt-export-modal-title"]';
    await annotatedShot(
      "export-song-modal",
      [
        { selector: `${songModal} .lt-export-option`, nth: 0, n: 1 },
        { selector: `${songModal} .lt-export-option`, nth: 1, n: 2 },
      ],
      { crop: { selector: songModal, margin: 16 } },
    );
    await closeModal(songModal);

    await rightClick(".lt-region-hotspot", { fx: 0.3 });
    await clickItem(".lt-context-menu button", L("Renderizar audio"));
    const renderModal = '[aria-labelledby="lt-render-modal-title"]';
    // The option checkboxes only: the scope radios share the class.
    const renderCheck = `${renderModal} .lt-render-check:has(input[type="checkbox"])`;
    // The dialog is taller than the screen: let it grow so every option shows.
    await withTallViewport(1500, () => annotatedShot(
      "render-modal",
      [
        { selector: `${renderModal} .lt-render-track-tools`, n: 1 },
        { selector: `${renderModal} .lt-render-track-list`, n: 2 },
        { selector: `${renderModal} .lt-export-option`, nth: 0, n: 3 },
        { selector: `${renderModal} .lt-export-option`, nth: 1, n: 4 },
        { selector: `${renderModal} .lt-render-grid`, n: 5 },
        { selector: renderCheck, nth: 0, n: 6 },
        { selector: renderCheck, nth: 1, n: 7 },
        { selector: renderCheck, nth: 2, n: 8 },
        { selector: renderCheck, nth: 3, n: 9 },
        { selector: renderCheck, nth: 4, n: 10 },
        { selector: `${renderModal} .lt-render-file-name`, n: 11 },
      ],
      { crop: { selector: renderModal, margin: 16 } },
    ));
    await closeModal(renderModal);

    // Session: export and the cloud live in the File menu.
    const fileMenu = `${tour("topbar-file-menu")} .lt-top-menu-trigger`;
    await (await $(fileMenu)).click();
    await browser.pause(600);
    await clickItem(".lt-top-menu-dropdown button", L("Exportar sesi"));
    // With the cloud available, export (and import) ask where first.
    if (await rectOf(".lt-storage-choice-modal")) {
      await shot("storage-choice", { selector: ".lt-storage-choice-modal", margin: 16 });
      await clickItem(".lt-storage-choice-modal button", L("Este equipo"));
    }
    const sessionModal = '[aria-labelledby="lt-export-session-modal-title"]';
    await annotatedShot(
      "export-session-modal",
      [
        { selector: `${sessionModal} .lt-export-option`, nth: 0, n: 1 },
        { selector: `${sessionModal} .lt-export-option`, nth: 1, n: 2 },
        { selector: `${sessionModal} .lt-export-option`, nth: 2, n: 3 },
      ],
      { crop: { selector: sessionModal, margin: 16 } },
    );
    await closeModal(sessionModal);

    await (await $(fileMenu)).click();
    await browser.pause(600);
    await clickItem(".lt-top-menu-dropdown button", L("Nube"));
    // The harness runs with the developer's own Drive account: wait for the
    // lists, then blur everything that is theirs (space used, file names).
    for (let i = 0; i < 30; i++) {
      const loading = await runInPage(
        (word: string) =>
          Array.from(document.querySelectorAll(".lt-cloud-modal .lt-cloud-note")).some((n) =>
            (n.textContent ?? "").toLowerCase().includes(word),
          ),
        L("Cargando").replace(/[.…]+$/, "").toLowerCase(),
      );
      if (!loading) break;
      await browser.pause(500);
    }
    await runInPage(() =>
      document
        .querySelectorAll<HTMLElement>(
          ".lt-cloud-modal .lt-cloud-quota > *:not(.lt-cloud-quota-bar):not(.lt-cloud-quota-hint), .lt-cloud-modal .lt-cloud-file-name, .lt-cloud-modal .lt-cloud-file-meta, .lt-cloud-modal .lt-cloud-file-size",
        )
        .forEach((el) => {
          el.style.filter = "blur(6px)";
        }),
    );
    await shot("cloud-panel", { selector: ".lt-cloud-modal", margin: 16 });
    await (await $(".lt-cloud-modal .lt-settings-modal-close")).click();
    await browser.pause(600);
  });

  // Video. LT_GUIDESHOTS_VIDEO = a test video (ffmpeg testsrc with audio);
  // it is placed over the first song with the same commands the library drag
  // uses, then the session is saved and reopened like a real one.
  it("video", async function () {
    const videoPath = process.env.LT_GUIDESHOTS_VIDEO;
    if (!videoPath) this.skip();
    await ensureSession();
    const song = await AppPage.songView();
    if (!song) throw new Error("no song loaded");
    const first = [...song.regions].sort((a, b) => a.startSeconds - b.startSeconds)[0];
    await browser.execute(
      async (file: string, at: number, length: number) => {
        const invoke = (
          window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> } }
        ).__TAURI_INTERNALS__.invoke;
        const result = (await invoke("import_video_files", { filePaths: [file], folderPath: null })) as {
          assets: Array<{ filePath: string; info: { durationSeconds: number } }>;
          skipped: unknown[];
        };
        if (!result.assets.length) throw new Error(`video not imported: ${JSON.stringify(result.skipped)}`);
        await invoke("place_video_clips", {
          items: result.assets.map((a) => ({ filePath: a.filePath, durationSeconds: Math.min(length, a.info.durationSeconds) })),
          timelineStartSeconds: at,
          targetTrackId: null,
        });
        await invoke("save_project");
      },
      videoPath as string,
      first.startSeconds,
      first.endSeconds - first.startSeconds,
    );
    // Opened from another session, like a real "open the project": the video
    // library and the "this session has video" notice follow a session
    // CHANGE, so reopening the same one would show neither.
    const scratch = path.join(os.tmpdir(), "lt-guide-scratch");
    rmSync(scratch, { recursive: true, force: true });
    mkdirSync(scratch, { recursive: true });
    await AppPage.createSession("Vacia", scratch);
    await browser.pause(2000);
    await AppPage.reopenSessionUntil(session, (s) => s.tracks.some((t) => t.kind === "video"), 180_000);
    await browser.pause(4000);
    if (await rectOf(".lt-video-setup-notice")) {
      await shot("video-notice", { selector: ".lt-video-setup-notice", margin: 12 });
      await (await $(await tagByText(".lt-video-setup-notice button", L("Ahora no"), "notice-no"))).click();
      await browser.pause(800);
    } else {
      console.log("[guideshots] SKIPPED video-notice: not shown");
    }
    await AppPage.resetShell();
    await browser.pause(3000);
    const loaded = await AppPage.songView();
    const videoTrack = loaded?.tracks.find((t) => t.kind === "video");
    const topLevel = loaded?.tracks.filter((t) => !t.parentTrackId && t.kind !== "video") ?? [];
    if (videoTrack && topLevel.length && loaded?.tracks[0]?.id !== videoTrack.id) {
      await AppPage.moveTrack({ trackId: videoTrack.id, insertBeforeTrackId: topLevel[0].id, parentTrackId: null });
      await browser.pause(1500);
    }
    // Close enough that the 90 s clip shows its thumbnail strip.
    await setTimelineView({ cameraX: 0, zoomLevel: 0.25 });
    await browser.pause(6000);

    // The track and its clip, with the clip's handles showing (hover).
    const clip = await rectOf(".lt-video-clip-hotspot");
    if (!clip) throw new Error("no video clip on screen");
    await browser
      .action("pointer", { id: "guide-mouse", parameters: { pointerType: "mouse" } })
      .move({ x: Math.round(clip.x + clip.w * 0.5), y: Math.round(clip.y + clip.h * 0.5) })
      .perform();
    await browser.pause(600);
    await annotatedShot(
      "video-track",
      [
        { selector: ".lt-video-track-header .lt-video-header-name", n: 1 },
        { selector: ".lt-video-track-header .lt-video-eye", n: 2, badge: "above" },
        { selector: ".lt-video-track-header .lt-video-solo", n: 3, badge: "above" },
        { selector: ".lt-video-clip-hotspot", n: 4, badge: "below" },
        { selector: ".lt-video-trim.is-end", n: 5, badge: "below" },
        { selector: ".lt-video-fade.is-in", n: 6, badge: "above" },
      ],
      { crop: { marks: 40 } },
    );

    // The clip's own menu.
    await rightClickAt(clip.x + clip.w * 0.4, clip.y + clip.h * 0.6);
    await menuShot("menu-video-clip", ".lt-video-clip-hotspot");

    // The library lists videos in their own section.
    await (await $(tour("side-nav-library"))).click();
    await browser.pause(1200);
    const hasSection = await runInPage(() => {
      const el = document.querySelector(".lt-library-video-section");
      el?.scrollIntoView({ block: "center" });
      return Boolean(el);
    });
    console.log(`[guideshots] library video section: ${hasSection}`);
    await browser.pause(600);
    await shot("library-videos", { selector: ".lt-library-video-section", margin: 12 });
    await (await $(tour("side-nav-library"))).click();
    await browser.pause(600);

    // The setup wizard. Choosing the second screen projects a test card on it
    // for a moment; Cancel at the end keeps the settings as they were.
    await AppPage.openSettings();
    await (await AppPage.settingsTab("video")).click();
    await browser.pause(1000);
    await (await $(await tagByText(".lt-settings-modal button", L("Asistente"), "wiz"))).click();
    await browser.pause(1500);
    const wizard = ".lt-video-wizard";
    const wizardButton = async (re: string) => {
      const ok = await runInPage((pattern: string) => {
        const b = Array.from(document.querySelectorAll(".lt-video-wizard button")).find((e) =>
          new RegExp(pattern, "i").test((e.textContent ?? "").trim()),
        ) as HTMLElement | undefined;
        b?.click();
        return Boolean(b);
      }, re);
      if (!ok) throw new Error(`wizard: no button /${re}/`);
      await browser.pause(1800);
    };
    await shot("video-wizard-1", { selector: wizard, margin: 12 });
    await wizardButton(Lre("Siguiente"));
    const cards = await runInPage(() => document.querySelectorAll(".lt-video-wizard-card").length);
    await runInPage((i: number) => (document.querySelectorAll(".lt-video-wizard-card")[i] as HTMLElement).click(), cards > 1 ? 1 : 0);
    await browser.pause(2500);
    for (let i = 2; i <= 6; i++) {
      const title = await runInPage(() => document.querySelector(".lt-video-wizard h2, .lt-video-wizard h3")?.textContent ?? "");
      console.log(`[guideshots] wizard step ${i}: ${title}`);
      await shot(`video-wizard-${i}`, { selector: wizard, margin: 12 });
      if (title.trim().toLowerCase() === L("Listo").toLowerCase()) break;
      if (title.toLowerCase().includes(L("Elige la pantalla").toLowerCase())) await wizardButton(Lre("Siguiente"));
      else if (title.toLowerCase().includes(L("Comprueba la imagen").toLowerCase())) await wizardButton(UI_LANG === "en" ? "^Yes, I (can )?see it$" : Lre("Sí, la veo"));
      else if (title.toLowerCase().startsWith(L("Sincronía (opcional)").split(" ")[0].toLowerCase())) await wizardButton(`^${L("Omitir").split(",")[0]}`);
      else await wizardButton(Lre("Siguiente"));
    }
    await wizardButton(Lre("Cancelar"));
    await browser.keys(["Escape"]);
    await browser.pause(800);

    // The question about a video's sound comes when a video is PLACED through
    // the app (the commands above skip it): double-click the library row.
    await (await $(tour("side-nav-library"))).click();
    await browser.pause(1200);
    await runInPage(() => document.querySelector(".lt-library-video-section")?.scrollIntoView({ block: "center" }));
    await (await $(".lt-library-video-section .lt-library-asset-row")).doubleClick();
    let prompt = false;
    for (let i = 0; i < 20 && !prompt; i++) {
      await browser.pause(500);
      prompt = Boolean(await rectOf(".lt-video-audio-prompt"));
    }
    if (prompt) {
      await shot("video-audio-prompt", { selector: ".lt-video-audio-prompt", margin: 12 });
      await (await $(await tagByText(".lt-video-audio-prompt button", L("No"), "audio-no"))).click();
      await browser.pause(1000);
      await browser.keys(["Control", "z"]);
      await browser.keys(["Control"]);
    } else {
      console.log("[guideshots] SKIPPED video-audio-prompt: not asked (choice remembered in settings?)");
    }
  });

  // Novedades de 1.14.0: arreglos de canción, «Nivelar volumen de
  // canciones…» y «Vamp entre canciones». Last on purpose: applying an
  // arrangement lengthens the song and shifts the rest of the set. Lanzar
  // solo esto con --mochaOpts.grep "1.14".
  it("novedades 1.14: arrangements, level songs, vamp between songs", async () => {
    await ensureSession();
    await AppPage.resetShell();
    await setTimelineView({ zoomLevel: 1, cameraX: 0 });

    // Arrangement editor, from the song menu. The first song of the shots
    // session has its sections marked (Intro, Verso, Coro…).
    const band = await tag(".lt-region-hotspot", "arr-song");
    // Near the start of the band: at zoom 1 the song is wider than the page.
    const bandBox = await rectOf(band);
    if (!bandBox) throw new Error("no song band");
    await rightClickAt(Math.max(bandBox.x, 0) + 160, bandBox.y + bandBox.h / 2);
    await (await $(await tagByExactText(".lt-context-menu button", L("Arreglo"), "menu-arr"))).click();
    await browser.pause(1200);
    if (!(await rectOf(".lt-structure-panel"))) throw new Error("arrangement panel did not open");
    if (await rectOf(".lt-structure-capture-button")) {
      await annotatedShot(
        "arrangement-capture",
        [
          { selector: ".lt-structure-detected", n: 1, pad: 4 },
          { selector: ".lt-structure-capture-button", n: 2, pad: 3 },
        ],
        { crop: { selector: ".lt-structure-panel", margin: 10 } },
      );
      await (await $(".lt-structure-capture-button")).click();
      await browser.pause(1500);
    }
    await (await $(await tagByExactText(".lt-structure-toolbar button", L("Nuevo"), "arr-new"))).click();
    await browser.pause(800);

    // Two more choruses at the end: click the chorus in the palette twice.
    // A clip shows it, then the still with every zone numbered.
    const chorus = await tagByText(".lt-structure-palette .lt-structure-chip", "Coro", "arr-chorus").catch(() =>
      tag(".lt-structure-palette .lt-structure-chip", "arr-chorus", 2),
    );
    const panel = await rectOf(".lt-structure-panel");
    if (!panel) throw new Error("no arrangement panel");
    const rec = new Recorder(
      cdp,
      "arrangement-build",
      { x: Math.max(0, panel.x - 10), y: Math.max(0, panel.y - 260), w: Math.min(1900, panel.w + 20), h: panel.h + 270 },
      outDir,
    );
    await rec.hold(0.8);
    await rec.click(chorus);
    await rec.hold(0.8);
    await rec.click(chorus);
    await rec.hold(1.2);
    await rec.click(".lt-structure-footer .is-primary");
    await rec.hold(2.5);
    await rec.encode();

    await annotatedShot(
      "arrangement-editor",
      [
        { selector: ".lt-structure-select", n: 1, pad: 3, badge: "above" },
        { selector: ".lt-structure-toolbar > button", nth: 0, n: 2, pad: 3, badge: "above" },
        { selector: ".lt-structure-toolbar > button", nth: 1, pad: 3 },
        { selector: ".lt-structure-toolbar > button", nth: 2, pad: 3 },
        { selector: ".lt-structure-toolbar > button", nth: 3, pad: 3 },
        { selector: ".lt-structure-palette", n: 3, pad: 4 },
        { selector: ".lt-structure-strip-wrap", n: 4, pad: 4 },
        { selector: ".lt-structure-footer .is-primary", n: 5, pad: 3 },
      ],
      { crop: { selector: ".lt-structure-panel", margin: 10 } },
    );
    await (await $(".lt-structure-close")).click();
    await browser.pause(1000);

    // The song in the ruler carries the arrangement's name. Zoom so the whole
    // (now longer) song fits in ~1100 px, then crop to its band and markers.
    const arranged = [...((await AppPage.songView())?.regions ?? [])].sort((a, b) => a.startSeconds - b.startSeconds)[0];
    if (arranged) {
      const zoom = 1100 / ((arranged.endSeconds - arranged.startSeconds) * 18);
      await setTimelineView({ zoomLevel: zoom, cameraX: arranged.startSeconds * zoom * 18 });
    }
    const songBand = await tag(".lt-region-hotspot", "arr-song-fit");
    const songBox = await rectOf(songBand);
    if (!songBox) throw new Error("no arranged song band");
    await annotatedShot("arrangement-ruler", [{ selector: songBand, n: 1, pad: 3 }], {
      crop: { x: Math.max(0, songBox.x - 30), y: Math.max(0, songBox.y - 30), w: Math.min(songBox.w + 60, 1900), h: 170 },
    });

    // Level song volumes: a set-wide action, so it lives in the File menu.
    await (await $(`${tour("topbar-file-menu")} .lt-top-menu-trigger`)).click();
    await browser.pause(500);
    await (await $(await tagByText(".lt-top-menu-dropdown button", L("Nivelar volumen de canciones"), "menu-level"))).click();
    await browser.pause(1500);
    await annotatedShot(
      "level-songs-setup",
      [
        { selector: ".lt-level-songs-groups", n: 1, pad: 4 },
        { selector: ".lt-level-songs-modal .lt-export-modal-actions .is-primary", n: 2, pad: 3 },
      ],
      { crop: { selector: ".lt-level-songs-modal", margin: 12 } },
    );
    await (await $(".lt-level-songs-modal .lt-export-modal-actions .is-primary")).click();
    let measured = false;
    for (let i = 0; i < 300 && !measured; i++) {
      await browser.pause(1000);
      measured = Boolean(await rectOf(".lt-level-songs-table"));
    }
    if (measured) {
      await browser.pause(800);
      await annotatedShot(
        "level-songs-result",
        [
          { selector: ".lt-level-songs-modal .lt-settings-field", n: 1, pad: 4 },
          { selector: ".lt-level-songs-table-wrap", n: 2, pad: 4 },
          { selector: ".lt-level-songs-modal .lt-export-modal-actions .is-primary", n: 3, pad: 3 },
        ],
        { crop: { selector: ".lt-level-songs-modal", margin: 12 } },
      );
    } else {
      console.log("[guideshots] SKIPPED level-songs-result: measuring did not finish in 5 minutes");
    }
    // On the result screen the secondary button is «Volver» (back to the
    // setup), not close, and Escape does not close it: a click on the
    // backdrop, outside the dialog, does.
    for (let i = 0; i < 3 && (await rectOf(".lt-level-songs-modal")); i++) {
      await browser
        .action("pointer", { id: "guide-mouse", parameters: { pointerType: "mouse" } })
        .move({ x: 24, y: 300 })
        .down({ button: 0 })
        .up({ button: 0 })
        .perform();
      await browser.pause(700);
    }
    if (await rectOf(".lt-level-songs-modal")) throw new Error("level songs modal did not close");

    // «Entre canciones» next to VAMP in the Live View.
    const viewBtn = (n: number) => `${tour("view-mode-switcher")} button:nth-of-type(${n})`;
    await (await $(viewBtn(3))).click();
    await browser.pause(2500);
    await annotatedShot(
      "live-vamp-between-songs",
      [
        { selector: ".lt-song-gap-vamp", n: 1, pad: 3 },
        { selector: ".lt-live-vamp", n: 2, pad: 3 },
      ],
      { crop: { selector: ".lt-live-settings", margin: 12 } },
    );
    await (await $(viewBtn(1))).click();
    await browser.pause(1200);
  });

  it("novedades 1.15: lyrics, song analysis, key changes, tempo and markers", async () => {
    await ensureSession();
    // Opening the session can put the stored language back: pin it again.
    if (UI_LANG === "en") {
      const lang = await runInPage(() => document.documentElement.lang || navigator.language);
      const shown = await runInPage(() => document.body.innerText.includes("SALTO DE MARCA"));
      console.log(`[guideshots] language check: html=${lang} spanishShown=${shown}`);
      if (shown) {
        await useAppLocale("en");
        await AppPage.waitUntilBooted();
        await ensureSession();
      }
    }
    await AppPage.resetShell();
    const invoke = (cmd: string, args: Record<string, unknown> = {}) =>
      browser.executeAsync(
        (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
          const w = window as unknown as {
            __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> };
          };
          w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
        },
        cmd,
        args,
      );
    const viewBtn = (n: number) => `${tour("view-mode-switcher")} button:nth-of-type(${n})`;
    const regions = [...((await AppPage.songView())?.regions ?? [])].sort((a, b) => a.startSeconds - b.startSeconds);
    // The 1.15 shots session (TestMultiplesAnalisis) has lyrics, a key change
    // and analysed markers on «Eres Todopoderoso».
    const song = regions.find((r) => /todopoderoso/i.test(r.name)) ?? regions[1];
    if (!song) throw new Error("no song to show");
    const length = song.endSeconds - song.startSeconds;
    const zoom = 1400 / (length * 18);
    await setTimelineView({ zoomLevel: zoom, cameraX: Math.max(0, song.startSeconds * zoom * 18 - 160) });
    await invoke("seek_transport", { positionSeconds: song.startSeconds + Math.min(60, length / 3) });
    await browser.pause(800);
    // The song band: the hotspot with most of its width on the page.
    const tagged = await runInPage(() => {
      document.querySelectorAll('[data-guide="song115"]').forEach((el) => el.removeAttribute("data-guide"));
      const el = Array.from(document.querySelectorAll(".lt-region-hotspot"))
        .map((e) => {
          const r = e.getBoundingClientRect();
          return { e, seen: r.height > 0 ? Math.min(r.right, window.innerWidth) - Math.max(r.left, 0) : 0 };
        })
        .filter(({ seen }) => seen > 0)
        .sort((a, b) => b.seen - a.seen)[0];
      el?.e.setAttribute("data-guide", "song115");
      return Boolean(el);
    });
    if (!tagged) throw new Error("no song band");
    const band = '[data-guide="song115"]';
    const bandBox = await rectOf(band);
    if (!bandBox) throw new Error("no song band box");
    const vp115 = await viewport();
    const cropLeft = Math.max(0, bandBox.x - 20);
    const cropTop = Math.max(0, bandBox.y - 14);
    const rulerCrop = {
      x: cropLeft,
      y: cropTop,
      w: Math.min(bandBox.x + bandBox.w + 20, vp115.w) - cropLeft,
      h: Math.min(170, vp115.h - cropTop),
    };
    /** data-guide=<name> on the nth match that is on the page and clickable. */
    const tagOnScreen = async (selector: string, name: string, nth = 0) => {
      const ok = await runInPage(
        (sel: string, tagName: string, index: number) => {
          document.querySelectorAll(`[data-guide="${tagName}"]`).forEach((el) => el.removeAttribute("data-guide"));
          const el = Array.from(document.querySelectorAll(sel)).filter((e) => {
            const r = e.getBoundingClientRect();
            if (!(r.width > 0 && r.height > 0 && r.left >= 40 && r.right <= window.innerWidth - 40)) return false;
            // Not under something else (the track header column covers the ruler's start).
            const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
            return top === e || e.contains(top);
          })[index];
          el?.setAttribute("data-guide", tagName);
          return Boolean(el);
        },
        selector,
        name,
        nth,
      );
      return ok ? `[data-guide="${name}"]` : null;
    };
    const centre = async (selector: string) => {
      const r = await rectOf(selector);
      if (!r) throw new Error(`${selector} not visible`);
      return { x: Math.round(r.x + r.w / 2), y: Math.round(r.y + r.h / 2) };
    };

    // Key change: the notch on the song band.
    if (await rectOf(".lt-key-change-hotspot")) {
      await annotatedShot(
        "key-change-notch",
        [{ selector: ".lt-key-change-hotspot", n: 1, pad: 4, badge: "below" }],
        { crop: rulerCrop },
      );
    } else {
      console.log("[guideshots] SKIPPED key-change-notch: the song has no key change");
    }

    // Song menu (analysis, key change at the cursor, count-in per song).
    await rightClick(band, { fx: 0.25 });
    await menuShot("menu-song", band);

    // BPM marker menu, with the ramp.
    const tempo = await tagOnScreen(".lt-tempo-hotspot:not(.lt-time-signature-hotspot)", "tempo115");
    if (tempo) {
      await rightClick(tempo);
      await menuShot("menu-tempo-marker", tempo);
    }

    // Several ruler markers selected with Ctrl+click.
    // Three section markers well apart, in ruler order (the DOM order is not).
    const spread = await runInPage(() => {
      const els = Array.from(document.querySelectorAll(".lt-marker-hotspot"))
        .map((e) => ({ e, r: e.getBoundingClientRect() }))
        .filter(({ r }) => r.width > 0 && r.height > 0 && r.left >= 40 && r.right <= window.innerWidth - 40)
        .sort((a, b) => a.r.left - b.r.left);
      const picked: Element[] = [];
      let lastX = -Infinity;
      for (const { e, r } of els) {
        if (r.left - lastX < 150) continue;
        picked.push(e);
        lastX = r.left;
      }
      ["m115a", "m115b", "m115c"].forEach((name, i) => {
        document.querySelectorAll(`[data-guide="${name}"]`).forEach((el) => el.removeAttribute("data-guide"));
        picked[i + 1]?.setAttribute("data-guide", name);
      });
      return picked.length;
    });
    const m1 = spread > 3 ? '[data-guide="m115a"]' : null;
    const m2 = spread > 3 ? '[data-guide="m115b"]' : null;
    const m3 = spread > 3 ? '[data-guide="m115c"]' : null;
    if (!m1 || !m2 || !m3) throw new Error("not enough ruler markers on the page");
    const [p1, p2, p3] = [await centre(m1), await centre(m2), await centre(m3)];
    const press = (p: { x: number; y: number }) => [
      { type: "pointerMove", duration: 0, x: p.x, y: p.y, origin: "viewport" },
      { type: "pointerDown", button: 0 },
      { type: "pointerUp", button: 0 },
      { type: "pause", duration: 300 },
    ];
    const idle = (n: number) => Array.from({ length: n }, () => ({ type: "pause", duration: 0 }));
    // One plain click, then two with Ctrl held: the key source holds Ctrl
    // across the pointer ticks of the same action.
    await browser.performActions([
      { type: "key", id: "kb115", actions: [...idle(4), { type: "keyDown", value: "\uE009" }, ...idle(8), { type: "keyUp", value: "\uE009" }] },
      {
        type: "pointer",
        id: "mouse115",
        parameters: { pointerType: "mouse" },
        actions: [...press(p1), { type: "pause", duration: 0 }, ...press(p2), ...press(p3), { type: "pause", duration: 0 }],
      },
    ]);
    await browser.releaseActions();
    await browser.pause(500);
    const selectedCount = await runInPage(() => document.querySelectorAll(".lt-marker-hotspot.is-selected").length);
    console.log(`[guideshots] ruler markers selected: ${selectedCount} (clicked at ${JSON.stringify([p1, p2, p3])})`);
    await annotatedShot(
      "ruler-marker-selection",
      [
        { selector: m1, n: 1, pad: 3, badge: "above" },
        { selector: m2, n: 2, pad: 3, badge: "above" },
        { selector: m3, n: 3, pad: 3, badge: "above" },
      ],
      { crop: rulerCrop },
    );
    await browser.keys(["Escape"]);
    await browser.pause(300);

    // Song tempo in the Warp popover.
    await (await $(band)).click();
    await browser.pause(600);
    await toolbarPanelShot("toolbar-warp", "toolbar-warp-panel");

    // Count style in the voice guide window.
    await popoverShots("topbar-voice-guide", "voice-guide-popover");

    // Analyze song: setup, then the review.
    await rightClick(band, { fx: 0.25 });
    await (await $(await tagByText(".lt-context-menu button", L("Analizar canción"), "menu-analyze"))).click();
    await browser.pause(1200);
    const modal = ".lt-song-analysis-modal";
    if (!(await rectOf(modal))) throw new Error("song analysis did not open");
    // The speech model (guide recognition) downloads once; fetch it first.
    if (await rectOf(".lt-song-analysis-callout .lt-song-analysis-button")) {
      await (await $(".lt-song-analysis-callout .lt-song-analysis-button")).click();
      for (let i = 0; i < 300 && (await rectOf(".lt-song-analysis-callout")); i++) await browser.pause(1000);
    }
    await annotatedShot(
      "song-analysis-setup",
      [
        { selector: `${modal} .lt-settings-field select`, nth: 0, n: 1, pad: 3 },
        { selector: `${modal} .lt-render-section`, n: 2, pad: 3 },
        { selector: `${modal} .lt-settings-field select`, nth: 1, n: 3, pad: 3 },
        { selector: `${modal} .lt-export-modal-actions .is-primary`, n: 4, pad: 3 },
      ],
      { crop: { selector: modal, margin: 12 } },
    );
    await (await $(`${modal} .lt-export-modal-actions .is-primary`)).click();
    let reviewed = false;
    for (let i = 0; i < 400 && !reviewed; i++) {
      await browser.pause(1000);
      reviewed = Boolean(await rectOf(`${modal} .lt-song-analysis-part`));
    }
    if (reviewed) {
      await browser.pause(800);
      const pages = await runInPage(() => {
        const body = document.querySelector(".lt-song-analysis-modal .lt-settings-modal-body") as HTMLElement | null;
        if (!body) return 1;
        body.setAttribute("data-guide", "analysis-body");
        body.scrollTop = 0;
        const overflow = body.scrollHeight - body.clientHeight;
        return overflow <= 8 ? 1 : Math.min(3, 1 + Math.ceil(overflow / (body.clientHeight - 60)));
      });
      for (let page = 0; page < pages; page++) {
        await runInPage((p: number) => {
          const body = document.querySelector('[data-guide="analysis-body"]') as HTMLElement | null;
          if (body) body.scrollTop = p * (body.clientHeight - 60);
        }, page);
        await browser.pause(400);
        await shot(`song-analysis-review${pages > 1 ? `-${page + 1}` : ""}`, { selector: modal, margin: 12 });
      }
    } else {
      console.log("[guideshots] SKIPPED song-analysis-review: the analysis did not finish");
    }
    // Close without applying: the backdrop, outside the dialog.
    for (let i = 0; i < 3 && (await rectOf(modal)); i++) {
      await browser
        .action("pointer", { id: "guide-mouse", parameters: { pointerType: "mouse" } })
        .move({ x: 24, y: 300 })
        .down({ button: 0 })
        .up({ button: 0 })
        .perform();
      await browser.pause(700);
    }

    // Lyrics in the Live View, a verse into the song.
    await invoke("seek_transport", { positionSeconds: song.startSeconds + Math.min(75, length / 3) });
    await (await $(viewBtn(3))).click();
    await browser.pause(2500);
    if (!(await rectOf(".lt-live-chart"))) {
      await (await $(".lt-live-chart-toggle")).click();
      await browser.pause(1200);
    }
    await annotatedShot(
      "live-lyrics",
      [
        { selector: ".lt-live-chart-toggle", n: 1, pad: 3 },
        { selector: ".lt-live-chart-tools", n: 2, pad: 3 },
        { selector: ".lt-live-chart-scroller", n: 3, pad: 4 },
      ],
      { crop: { marks: 40 } },
    );
    await (await $(`.lt-live-chart button[aria-label="${L("Editar letra y sincronía")}"]`)).click();
    await browser.pause(1200);
    if (await rectOf(".lt-chart-editor")) {
      await shot("lyrics-editor", { selector: ".lt-chart-editor", margin: 12 });
      await browser.keys(["Escape"]);
      await browser.pause(500);
      if (await rectOf(".lt-chart-editor")) {
        await (await $(await tagByExactText(".lt-chart-editor button", L("Cancelar"), "chart-cancel"))).click();
        await browser.pause(500);
      }
    }
    // A song without lyrics shows how to add them.
    const bare = regions.find((r) => r.id !== song.id);
    if (bare) {
      await invoke("seek_transport", { positionSeconds: bare.startSeconds + 20 });
      // Long enough for the «selections cleared» toast to go away.
      await browser.pause(5000);
      if (await rectOf(".lt-live-chart-empty")) {
        await annotatedShot("live-lyrics-empty", [{ selector: ".lt-live-chart-empty-actions", n: 1, pad: 4 }], {
          crop: { selector: ".lt-live-chart", margin: 12 },
        });
      }
    }
    await (await $(viewBtn(1))).click();
    await browser.pause(1200);
  });

  // The PHONE layout from this desktop build: the frontend switches to it from
  // an Android user agent. For the mobile images that only need the phone UI
  // (the selection bar) when no debug APK can be built — whisper-rs-sys does
  // not cross-compile for Android on Windows. Same marks as
  // tests/android/guide-shots/shots.ts (trackSelect, clipSelect), same demo
  // song, and a 915x412 @2 viewport, the emulator's 1828x822 frames. It
  // changes the page for good, so it is the LAST step.
  it("novedades 1.16: mix scenes, MIDI map mode, network sessions, song templates", async () => {
    await ensureSession();
    // Opening the session can put the stored language back: pin it again.
    if (UI_LANG === "en" && (await runInPage(() => document.body.innerText.includes("SALTO DE MARCA")))) {
      await useAppLocale("en");
      await AppPage.waitUntilBooted();
      await ensureSession();
    }
    await AppPage.resetShell();
    const setViewMode = (mode: string) =>
      browser.execute((m: string) => (window as any).__ltE2E.setViewMode(m), mode);
    const fileMenu = `${tour("topbar-file-menu")} .lt-top-menu-trigger`;

    // Mix scenes: the editor, from the File menu, with the quick «band down»
    // scene the button creates (on the throwaway copy of the session).
    await (await $(fileMenu)).click();
    await browser.pause(600);
    await (await $(await tagByText(".lt-top-menu-dropdown button", L("Escenas de mezcla"), "scenes-item"))).click();
    await browser.pause(900);
    const sceneModal = ".lt-scene-modal";
    if (!(await rectOf(".lt-scene-list-select"))) {
      await (await $(".lt-scene-add.is-template")).click();
      await browser.pause(900);
    }
    await annotatedShot(
      "mix-scenes-editor",
      [
        { selector: ".lt-scene-list", n: 1, pad: 2 },
        { selector: ".lt-scene-add.is-template", n: 2, pad: 2 },
        { selector: ".lt-scene-detail-head", n: 3, pad: 2 },
        { selector: ".lt-scene-rules", n: 4, pad: 2 },
        { selector: ".lt-scene-preview", n: 5, pad: 2 },
      ],
      { crop: { selector: sceneModal, margin: 12 } },
    );
    await browser.keys(["Escape"]);
    await browser.pause(600);
    if (await rectOf(sceneModal)) {
      await (await $(`${sceneModal} button.is-primary`)).click();
      await browser.pause(600);
    }

    // The scene buttons in the Live view.
    await setViewMode("live");
    await browser.pause(1500);
    if (await rectOf(".lt-live-scenes")) {
      await annotatedShot("scene-buttons-live", [{ selector: ".lt-live-scenes", n: 1, pad: 4 }], {
        crop: { selector: ".lt-live-scenes", margin: 120 },
      });
    } else {
      console.log("[guideshots] SKIPPED scene-buttons-live: no scene bar");
    }

    // New song from a template: the arrow next to «+ New song» (Compact).
    await setViewMode("compact");
    await browser.pause(1500);
    if (await rectOf(".lt-new-song-template-toggle")) {
      await (await $(".lt-new-song-template-toggle")).click();
      await browser.pause(700);
      await annotatedShot(
        "new-song-template-menu",
        [
          { selector: ".lt-new-song-template-toggle", n: 1, pad: 3 },
          { selector: ".lt-new-song-template-menu", n: 2, pad: 3 },
        ],
        { crop: { marks: 60 } },
      );
      await browser.keys(["Escape"]);
      await browser.pause(400);
    } else {
      console.log("[guideshots] SKIPPED new-song-template-menu: no template arrow");
    }
    await setViewMode("daw");
    await browser.pause(1500);
    await AppPage.resetShell();

    // MIDI Map mode (Ctrl+M): every learnable control is tinted.
    await browser.keys(["Control", "m"]);
    await browser.pause(900);
    if (await rectOf(".lt-midi-map-banner")) {
      // The banner sits at the bottom: move it up, next to the track headers.
      if (await rectOf(".lt-midi-map-banner-move")) {
        await (await $(".lt-midi-map-banner-move")).click();
        await browser.pause(500);
      }
      const banner = await rectOf(".lt-midi-map-banner");
      const header = await rectOf(".lt-track-header .lt-midi-mappable-layer");
      const marks = [
        { selector: ".lt-midi-map-banner", n: 1, pad: 3 },
        ...(header ? [{ selector: ".lt-track-header .lt-midi-mappable-layer", n: 2, pad: 2 }] : []),
      ];
      const right = Math.max((banner?.x ?? 0) + (banner?.w ?? 0), 700) + 24;
      await annotatedShot("midi-map-mode", marks, {
        crop: { x: 0, y: Math.max(0, (banner?.y ?? 0) - 24), w: right, h: 520 },
      });
      await browser.keys(["Escape"]);
      await browser.pause(600);
    } else {
      console.log("[guideshots] SKIPPED midi-map-mode: no banner");
    }

    // Settings › MIDI Learn: controller profiles and the 1-8 strips.
    await AppPage.openSettings();
    await (await AppPage.settingsTab("midiLearn")).click();
    await browser.pause(900);
    await (await $(await tagByText(".lt-midi-learn-view-tabs button", L("Mezclador"), "midi-mixer-view"))).click();
    await browser.pause(700);
    await annotatedShot(
      "midi-learn-mixer",
      [
        { selector: ".lt-midi-learn-activate", n: 1, pad: 2 },
        { selector: ".lt-midi-profiles", n: 2, pad: 2 },
        { selector: ".lt-midi-learn-view-tabs", n: 3, pad: 2 },
      ],
      { crop: { selector: ".lt-settings-tab-panels", margin: 4 } },
    );
    await browser.keys(["Escape"]);
    await AppPage.resetShell();

    // Settings › Editing: the template for new songs and the track layout,
    // each cropped to its own field.
    await AppPage.openSettings();
    await (await AppPage.settingsTab("editing")).click();
    await browser.pause(900);
    const fieldShot = async (selector: string, text: string, name: string, tag: string) => {
      const target = await tagByText(selector, text, tag);
      await runInPage((sel: string) => document.querySelector(sel)?.scrollIntoView({ block: "center" }), target);
      await browser.pause(500);
      await shot(name, { selector: target, margin: 10 });
    };
    await fieldShot(".lt-settings-field", L("Plantilla para canciones nuevas"), "settings-song-template", "song-template-field");
    await fieldShot(".lt-settings-field", L("Pistas de cada canción"), "settings-song-track-layout", "song-layout-field");
    await browser.keys(["Escape"]);
    await AppPage.resetShell();

    // Network sessions: the side bar's «Network» window, host and join tabs.
    // The device name and the PINs are the machine's own: blur them.
    await (await $(".lt-network-nav")).click();
    await browser.pause(900);
    const blurNetworkFields = () =>
      runInPage(() => {
        document
          .querySelectorAll<HTMLElement>(".lt-network-modal input, .lt-network-modal .lt-network-row-name")
          .forEach((el) => {
            el.style.filter = "blur(5px)";
          });
      });
    await blurNetworkFields();
    await annotatedShot(
      "network-host",
      [
        { selector: ".lt-network-tabs", n: 1, pad: 2 },
        { selector: ".lt-network-form", n: 2, pad: 2 },
        { selector: ".lt-network-button.is-primary", n: 3, pad: 3 },
      ],
      { crop: { selector: ".lt-network-modal", margin: 12 } },
    );
    await (await $(".lt-network-tab:nth-of-type(2)")).click();
    await browser.pause(1200);
    await blurNetworkFields();
    await shot("network-join", { selector: ".lt-network-modal", margin: 12 });
    await (await $(".lt-network-modal .lt-settings-modal-close")).click();
    await browser.pause(600);
    await AppPage.resetShell();
  });

  it("novedades 1.17: redundancy settings, analyze all songs", async () => {
    await ensureSession();
    await AppPage.resetShell();

    // Redundancy: the settings tab, one capture per screenful (it is long:
    // role, main, pilot tone and backup sections). Not added to the
    // «settings tabs» step so settings-overview keeps its numbering.
    await AppPage.openSettings();
    const tab = await AppPage.settingsTab("redundancy");
    if (await tab.isExisting()) {
      await tab.click();
      await browser.pause(1200);
      // The PINs, addresses and trusted machine names are the REAL ones of
      // whoever runs this.
      await runInPage(() => {
        document
          .querySelectorAll<HTMLElement>(".lt-redundancy-settings input:not([type]), .lt-redundancy-settings input[type='text'], .lt-redundancy-settings input[inputmode], .lt-redundancy-trusted li")
          .forEach((el) => {
            el.style.filter = "blur(5px)";
          });
      });
      const pages = await runInPage(() => {
        const scroller = document.querySelector(".lt-settings-tab-panels");
        if (!scroller) return 1;
        scroller.scrollTop = 0;
        const overflow = scroller.scrollHeight - scroller.clientHeight;
        if (overflow <= 8) return 1;
        return Math.min(4, 1 + Math.ceil(overflow / (scroller.clientHeight - 80)));
      });
      for (let page = 0; page < pages; page++) {
        await runInPage((p: number) => {
          const scroller = document.querySelector(".lt-settings-tab-panels");
          if (scroller) scroller.scrollTop = p * (scroller.clientHeight - 80);
        }, page);
        await browser.pause(400);
        await shot(`redundancy-settings-${page + 1}`, { selector: ".lt-settings-tab-panels", margin: 4 });
      }
    } else {
      console.log("[guideshots] SKIPPED redundancy-settings: no tab");
    }
    await browser.keys(["Escape"]);
    await browser.pause(600);
    await AppPage.resetShell();

    // Analyze all songs: the setup, from the File menu (never run here: it
    // would rewrite the session copy's markers and take minutes).
    const fileMenu = `${tour("topbar-file-menu")} .lt-top-menu-trigger`;
    await (await $(fileMenu)).click();
    await browser.pause(600);
    await (
      await $(await tagByText(".lt-top-menu-dropdown button", L("Analizar todas las canciones"), "analyze-all-item"))
    ).click();
    await browser.pause(1200);
    const batch = ".lt-batch-analysis-modal";
    if (await rectOf(batch)) {
      await annotatedShot(
        "song-analysis-batch",
        [
          { selector: `${batch} .lt-batch-analysis-all`, n: 1, pad: 3 },
          { selector: `${batch} .lt-batch-analysis-list`, n: 2, pad: 3 },
          { selector: `${batch} .lt-export-modal-actions .is-primary`, n: 3, pad: 3 },
        ],
        { crop: { selector: batch, margin: 12 } },
      );
      await browser.keys(["Escape"]);
      await browser.pause(600);
    } else {
      console.log("[guideshots] SKIPPED song-analysis-batch: no modal");
    }
    await AppPage.resetShell();
  });

  it("novedades 1.19: grid, tempo and key tracks, medley, song details, collect files, custom cues, cleanup", async () => {
    await ensureSession();
    await AppPage.resetShell();
    const view = async () => (await AppPage.songView())!;
    const clickMenuItem = async (text: string, name: string) => {
      await (await $(await tagByText(".lt-context-menu button", L(text), name))).click();
      await browser.pause(900);
    };

    // Grid menu, next to the snap button.
    const gridButton = ".lt-grid-menu > button";
    await (await $(gridButton)).click();
    await browser.pause(600);
    await annotatedShot(
      "toolbar-grid-menu",
      [
        { selector: gridButton, pad: 2 },
        { selector: ".lt-grid-menu-panel", pad: 2 },
      ],
      { style: "spotlight", crop: { marks: 30 } },
    );
    await browser.keys(["Escape"]);
    await browser.pause(400);
    if (await rectOf(".lt-grid-menu-panel")) await (await $(gridButton)).click();
    await AppPage.resetShell();

    // Tempo and key tracks: the track menu that adds them, then the two lanes.
    await setTimelineView({ zoomLevel: 0.0625 });
    await setTimelineView({ cameraX: 0 });
    await rightClick(".lt-track-header:not(.is-tempo):not(.is-pitch)", { fx: 0.4 });
    await menuShot("menu-add-tempo-key-tracks", ".lt-track-header:not(.is-tempo):not(.is-pitch)");
    for (const label of ["Añadir pista de tempo", "Añadir pista de tono"]) {
      await rightClick(".lt-track-header:not(.is-tempo):not(.is-pitch)", { fx: 0.4 });
      if (await rectOf(".lt-context-menu")) {
        const has = await runInPage(
          (needle: string) =>
            Array.from(document.querySelectorAll(".lt-context-menu button")).some((b) =>
              (b.textContent ?? "").toLowerCase().includes(needle.toLowerCase()),
            ),
          L(label),
        );
        if (has) await clickMenuItem(label, "add-lane");
        else await browser.keys(["Escape"]);
      }
    }
    await browser.pause(1200);
    const tempoHeader = await rectOf(".lt-track-header.is-tempo");
    const pitchHeader = await rectOf(".lt-track-header.is-pitch");
    if (!tempoHeader || !pitchHeader) throw new Error("tempo/key tracks did not appear");
    // A key change in the middle of the first song, so the lane shows one.
    const first = [...(await view()).regions].sort((a, b) => a.startSeconds - b.startSeconds)[0];
    const lanes = await rectOf(".lt-track-layers");
    if (!lanes) throw new Error("no lanes");
    const cam = await runInPage(() =>
      (window as unknown as { __ltE2E: { getTimelineView: () => { cameraX: number; zoomLevel: number } } }).__ltE2E.getTimelineView(),
    );
    const pxPerSecond = cam.zoomLevel * 18;
    const midX = lanes.x + (first.startSeconds + (first.endSeconds - first.startSeconds) * 0.5) * pxPerSecond - cam.cameraX;
    await browser
      .action("pointer", { id: "guide-mouse", parameters: { pointerType: "mouse" } })
      .move({ x: Math.round(midX), y: Math.round(pitchHeader.y + pitchHeader.h / 2) })
      .down()
      .up()
      .pause(80)
      .down()
      .up()
      .perform();
    await browser.pause(700);
    if (await rectOf("#lt-dialog-input")) {
      await browser.keys(["Control", "a"]);
      await browser.keys(["Control"]);
      await browser.keys(["2", "Enter"]);
    } else if (await rectOf(".lt-context-menu")) {
      const plusTwo = await runInPage(() => {
        const b = Array.from(document.querySelectorAll<HTMLButtonElement>(".lt-context-menu button")).find((el) =>
          /^\+2\b/.test((el.textContent ?? "").trim()),
        );
        b?.click();
        return Boolean(b);
      });
      if (!plusTwo) await browser.keys(["Escape"]);
    }
    await browser.pause(1500);
    const ruler = await rectOf(tour("timeline-ruler"));
    const vp = await viewport();
    if (!ruler) throw new Error("no ruler");
    const top = ruler.y - 8;
    const bottom = Math.max(tempoHeader.y + tempoHeader.h, pitchHeader.y + pitchHeader.h) + 8;
    await annotatedShot(
      "tempo-key-tracks",
      [
        { selector: ".lt-track-header.is-tempo", n: 1, pad: 2 },
        { selector: ".lt-track-header.is-pitch", n: 2, pad: 2 },
      ],
      { crop: { x: Math.max(0, tempoHeader.x - 8), y: top, w: Math.min(vp.w - tempoHeader.x + 8, 1400), h: bottom - top } },
    );
    await AppPage.resetShell();

    // Medley wizard and song details, both from the song's menu.
    const regionBar = ".lt-region-hotspot";
    await rightClick(regionBar, { fx: 0.3 });
    await clickMenuItem("Crear medley", "medley-item");
    if (await rectOf(".lt-medley-modal")) {
      await shot("medley-dialog", { selector: ".lt-medley-modal", margin: 12 });
      await runInPage(() => {
        const close = document.querySelector<HTMLButtonElement>(".lt-medley-modal .lt-settings-modal-close");
        close?.click();
      });
      await browser.keys(["Escape"]);
      await browser.pause(600);
    } else {
      console.log("[guideshots] SKIPPED medley-dialog: no modal");
    }
    await AppPage.resetShell();
    await rightClick(regionBar, { fx: 0.3 });
    await clickMenuItem("Datos de la canción", "song-info-item");
    const songInfo = '[aria-labelledby="lt-song-info-title"] .lt-settings-modal';
    if (await rectOf(songInfo)) {
      await shot("song-details", { selector: songInfo, margin: 12 });
      await (await $(await tagByText(`${songInfo} button`, L("Ahora no"), "song-info-later"))).click();
      await browser.pause(600);
    } else {
      console.log("[guideshots] SKIPPED song-details: no modal");
    }
    await AppPage.resetShell();

    // Collect files, from File › Tools. The file list carries real paths
    // (the account name): blurred.
    await (await $(`${tour("topbar-file-menu")} .lt-top-menu-trigger`)).click();
    await browser.pause(600);
    await (await $(await tagByText(".lt-top-menu-dropdown button", L("Recopilar archivos en la sesión"), "collect-item"))).click();
    await browser.pause(2500);
    const collect = '[aria-labelledby="lt-collect-files-title"]';
    if (await rectOf(collect)) {
      await runInPage((sel: string) => {
        document.querySelectorAll<HTMLElement>(`${sel} li, ${sel} code, ${sel} .lt-path`).forEach((el) => {
          el.style.filter = "blur(5px)";
        });
      }, collect);
      await shot("collect-files", { selector: collect, margin: 12 });
      await browser.keys(["Escape"]);
      await browser.pause(600);
      await runInPage(() => (document.querySelector(".lt-modal-backdrop") as HTMLElement | null)?.click());
      await browser.pause(400);
    } else {
      console.log("[guideshots] SKIPPED collect-files: no modal");
    }
    await AppPage.resetShell();

    // Custom announcements: the group in the marker type list.
    const rulerBox = await rectOf(tour("timeline-ruler"));
    if (!rulerBox) throw new Error("no ruler");
    await rightClickAt(rulerBox.x + rulerBox.w * 0.35, rulerBox.y + 30);
    await clickMenuItem("Crear Marca", "create-marker-item");
    await menuShot("menu-marker-kind-custom-cues", null);
    await AppPage.resetShell();

    // Settings › Storage: delete unused audio.
    await AppPage.openSettings();
    await (await AppPage.settingsTab("storage")).click();
    await browser.pause(1500);
    const cleanup = await tagByText(".lt-settings-field", L("Limpiar datos de la sesión"), "cleanup-field");
    await runInPage((sel: string) => document.querySelector(sel)?.scrollIntoView({ block: "center" }), cleanup);
    await browser.pause(1500);
    await shot("settings-cleanup", { selector: cleanup, margin: 10 });
    await browser.keys(["Escape"]);
    await AppPage.resetShell();
  });

  // How-to «Crea tu propia plantilla» (song-templates.mdx): a small session
  // with the band's folders and their rules, then a real multitrack dropped on
  // it. Its own session, because the shots session has 58 flat tracks and no
  // folders: a template drawn on it reads as a mess, not as an example.
  it("how-to: own song template", async () => {
    const es = UI_LANG !== "en";
    const goldenAudio = path.join(path.dirname(golden), "audio");
    const songDirs = readdirSync(goldenAudio, { withFileTypes: true }).filter((d) => d.isDirectory());
    const source =
      songDirs.find((d) => d.name.startsWith("Rey de Reyes")) ??
      songDirs.sort(
        (a, b) => readdirSync(path.join(goldenAudio, b.name)).length - readdirSync(path.join(goldenAudio, a.name)).length,
      )[0];
    if (!source) throw new Error("own template: the shots session has no song folder under audio/");
    const songName = source.name.startsWith("Rey de Reyes") ? "Rey de Reyes" : source.name;

    // The demo: a library place with the song's stems, and a session with the
    // template's tracks only. Hard links: the stems are hundreds of MB.
    const demoDir = path.join(os.tmpdir(), "lt-guide-template-demo");
    rmSync(demoDir, { recursive: true, force: true });
    const stemsRoot = path.join(demoDir, "Multitracks");
    const stemsDir = path.join(stemsRoot, songName);
    mkdirSync(stemsDir, { recursive: true });
    mkdirSync(path.join(demoDir, "session"), { recursive: true });
    for (const file of readdirSync(path.join(goldenAudio, source.name))) {
      if (!/\.(wav|mp3|flac|aif+|m4a|ogg)$/i.test(file)) continue;
      const from = path.join(goldenAudio, source.name, file);
      const to = path.join(stemsDir, file.trim().replace(/\s+(\.[^.]+)$/, "$1"));
      try {
        linkSync(from, to);
      } catch {
        copyFileSync(from, to);
      }
    }
    const stemCount = readdirSync(stemsDir).length;

    let n = 0;
    const id = () => `track_template_demo_${n++}`;
    const track = (
      name: string,
      kind: "audio" | "folder",
      color: string,
      matchAliases: string[],
      parentTrackId: string | null = null,
    ) => ({
      id: id(),
      name,
      kind,
      parentTrackId,
      volume: 1,
      pan: 0,
      muted: false,
      solo: false,
      transposeEnabled: true,
      audioTo: parentTrackId ? "inherit" : "master",
      color,
      autoCreated: false,
      matchAliases,
    });
    const guides = track(es ? "Guías" : "Guides", "folder", "#94A3B8", []);
    const tracks = [
      guides,
      track("Click", "audio", "#94A3B8", ["click", "metronome", "metronomo"], guides.id),
      track(es ? "Guía" : "Guide", "audio", "#94A3B8", ["guide", "guia", "cues"], guides.id),
      track(es ? "Batería" : "Drums", "folder", "#E35D5B", ["drums", "bateria", "perc", "loop"]),
      track(es ? "Bajo" : "Bass", "audio", "#F59E0B", ["bass", "bajo"]),
      track(es ? "Guitarras" : "Guitars", "folder", "#EAB308", ["eg", "ag", "guitar", "guitarra", "gtr"]),
      track(es ? "Teclados" : "Keys", "folder", "#3B82F6", ["keys", "key", "piano", "synth", "pad", "organ"]),
      track(es ? "Voces" : "Vocals", "folder", "#A855F7", ["alto", "tenor", "soprano", "bgv", "bgvs", "choir", "coro"]),
      track(es ? "Efectos" : "FX", "folder", "#14B8A6", ["fx", "efectos"]),
    ];
    const demoSession = path.join(demoDir, "session", "Plantilla demo.ltsession");
    writeFileSync(
      demoSession,
      JSON.stringify(
        {
          version: 7,
          id: "song_template_demo",
          title: es ? "Plantilla de banda" : "Band template",
          artist: null,
          key: null,
          bpm: 70,
          timeSignature: "4/4",
          durationSeconds: 60,
          tempoMarkers: [],
          timeSignatureMarkers: [],
          regions: [],
          tracks,
          clips: [],
          midiClips: [],
          sectionMarkers: [],
        },
        null,
        2,
      ),
    );

    const invoke = (cmd: string, args: Record<string, unknown> = {}) =>
      browser.executeAsync(
        (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
          const w = window as unknown as {
            __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> };
          };
          w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
        },
        cmd,
        args,
      );
    const original = (await invoke("get_settings")) as Record<string, unknown>;
    const locale = UI_LANG === "en" ? "en" : original.locale;
    try {
      // Shared tracks: the session's rules organise the drop on their own,
      // with no default template that would add its own tracks.
      await invoke("save_settings", {
        settings: {
          ...original,
          locale,
          songTrackLayout: "shared",
          defaultSongTemplate: null,
          libraryMode: "folders",
          libraryPlaces: [stemsRoot],
        },
      });
      await AppPage.reopenSessionUntil(demoSession, (s) => s.tracks.length === tracks.length && s.regions.length === 0);
      await AppPage.resetShell();
      await browser.pause(2500);
      const vp = await viewport();
      const headersBox = async (extra: number) => {
        const box = await runInPage(() => {
          const rects = Array.from(document.querySelectorAll(".lt-track-header"))
            .map((el) => el.getBoundingClientRect())
            .filter((r) => r.width > 0 && r.height > 0);
          if (!rects.length) return null;
          const x = Math.min(...rects.map((r) => r.left));
          const y = Math.min(...rects.map((r) => r.top));
          return {
            x,
            y,
            w: Math.max(...rects.map((r) => r.right)) - x,
            h: Math.max(...rects.map((r) => r.bottom)) - y,
          };
        });
        if (!box) throw new Error("own template: no track headers");
        const x = Math.max(0, box.x - 8);
        const y = Math.max(0, box.y - 8);
        return { x, y, w: Math.min(vp.w - x, box.w + 16 + extra), h: Math.min(vp.h - y, box.h + 16) };
      };

      // 1) The structure: folders and loose tracks, with their colours.
      const guitarsName = es ? "Guitarras" : "Guitars";
      const guitars = await tagByText(".lt-track-header.is-folder", guitarsName, "tpl-guitars");
      const click = await tagByText(".lt-track-header:not(.is-folder)", "Click", "tpl-click");
      await annotatedShot(
        "template-structure",
        [
          { selector: guitars, n: 1, pad: 2 },
          { selector: click, n: 2, pad: 2 },
        ],
        { crop: await headersBox(0) },
      );

      // 2) The rules of a folder: its context menu, then the dialog.
      await rightClick(guitars);
      const rulesItem = await tagByText(".lt-context-menu button", L("Reglas de coincidencia"), "tpl-rules-item");
      await annotatedShot("template-rules-menu", [{ selector: rulesItem, n: 1, pad: 2 }], {
        crop: { selector: ".lt-context-menu", margin: 40 },
      });
      await (await $(rulesItem)).click();
      await (await $("#lt-dialog-input")).waitForDisplayed({ timeout: 5000 });
      await browser.pause(500);
      const dialog = await runInPage(() => {
        const input = document.querySelector("#lt-dialog-input");
        const box = input?.closest("[role=dialog], dialog, .lt-dialog, .lt-modal") as HTMLElement | null;
        box?.setAttribute("data-guide", "tpl-rules-dialog");
        return Boolean(box);
      });
      await annotatedShot("template-rules-dialog", [{ selector: "#lt-dialog-input", n: 1, pad: 3 }], {
        crop: dialog ? { selector: '[data-guide="tpl-rules-dialog"]', margin: 12 } : { marks: 140 },
      });
      await browser.keys(["Escape"]);
      await browser.pause(500);

      // 3) File › Save as template… (not clicked: it opens the system dialog).
      const fileMenu = `${tour("topbar-file-menu")} .lt-top-menu-trigger`;
      await (await $(fileMenu)).click();
      await browser.pause(600);
      const saveItem = await tagByText(".lt-top-menu-dropdown button", L("Guardar como plantilla"), "tpl-save-item");
      await annotatedShot("template-save-menu", [{ selector: saveItem, n: 1, pad: 2 }], {
        crop: { selector: ".lt-top-menu-dropdown", margin: 16 },
      });
      await browser.keys(["Escape"]);
      await browser.pause(400);
      await AppPage.resetShell();

      // 4) The payoff: drag the multitrack folder from the library and every
      // stem falls into its folder.
      await AppPage.openLibrary();
      await browser.pause(1200);
      if (await rectOf(".lt-folder-library-session-toggle")) {
        await (await $(".lt-folder-library-session-toggle")).click();
        await browser.pause(800);
      }
      if (!(await rectOf(".lt-folder-library-row.is-folder"))) {
        await (await $(await tag(".lt-folder-library-place-toggle", "tpl-place"))).click();
        await browser.pause(1200);
      }
      const songRow = await tagByText(".lt-folder-library-row.is-folder", songName, "tpl-song-row");
      const lanes = await rectOf(".lt-track-layers");
      if (!lanes) throw new Error("own template: no lanes");
      const panel = await rectOf(".lt-library-panel, .lt-folder-library");
      const rec = new Recorder(cdp, "template-drop", { x: 0, y: 0, w: vp.w, h: vp.h }, outDir, {
        x: (panel?.x ?? 0) + (panel?.w ?? 300) * 0.6,
        y: 600,
      });
      await rec.hold(0.6);
      await rec.dragTo({ x: lanes.x + 120, y: lanes.y + 160 }, 1600, { from: songRow });
      await rec.hold(1.2);
      const toastSeen = Boolean(await rectOf(".lt-template-drop-toast"));
      await rec.hold(2.4);
      const view = await AppPage.songView();
      const byId = new Map((view?.tracks ?? []).map((t) => [t.id, t]));
      const looseOk = new Set(["Click", es ? "Guía" : "Guide", es ? "Bajo" : "Bass"]);
      const misplaced = (view?.clips ?? []).filter((c) => {
        const t = byId.get(c.trackId);
        return !t || (!t.parentTrackId && !looseOk.has(t.name));
      });
      if ((view?.clips.length ?? 0) < stemCount || misplaced.length || !toastSeen) {
        throw new Error(
          `own template: ${view?.clips.length ?? 0}/${stemCount} clips, ${misplaced.length} outside a folder, toast ${toastSeen}`,
        );
      }
      await rec.encode();

      // 5) The result as a still: the folders with their new tracks.
      await AppPage.resetShell();
      await browser.pause(1200);
      await shot("template-drop-result", await headersBox(520));
    } finally {
      await invoke("save_settings", { settings: { ...original, locale } });
      await AppPage.reopenSessionUntil(session, (s) => s.regions.length >= 2, 180_000).catch(() => undefined);
      await AppPage.resetShell().catch(() => undefined);
    }
  });

  it("mobile 1.15: selection bar (phone layout)", async () => {
    const phoneDir = path.join(repoRoot, "apps", "website", "public", "guide", UI_LANG === "en" ? "mobile-en" : "mobile");
    mkdirSync(phoneDir, { recursive: true });
    shotDir = phoneDir;
    await cdp("Emulation.setUserAgentOverride", {
      userAgent:
        "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Mobile Safari/537.36",
      platform: "Linux armv8l",
    });
    await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await cdp("Emulation.setDeviceMetricsOverride", { width: 915, height: 412, deviceScaleFactor: 2, mobile: true });
    await runInPage(() => window.location.reload());
    await browser.pause(5000);
    await AppPage.waitUntilBooted();
    // The reload puts the stored language back: pin English again.
    if (UI_LANG === "en") {
      await useAppLocale("en");
      await AppPage.waitUntilBooted();
    }
    // The phone landing, then its demo song (the one the mobile set shows).
    if (await rectOf(".lt-timeline-shell")) {
      await (await $(`${tour("side-nav-sessions")}`)).click().catch(() => undefined);
    }
    for (let i = 0; i < 20 && !(await rectOf(tour("landing-demo-song"))); i++) await browser.pause(500);
    await (await $(tour("landing-demo-song"))).click();
    for (let i = 0; i < 60 && !(await rectOf(".lt-timeline-shell")); i++) await browser.pause(500);
    await browser.pause(6000);
    await dismissVideoNotice();
    const tap = async (x: number, y: number) => {
      await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await browser.pause(900);
    };
    const centre = async (selector: string) => {
      const r = await rectOf(selector);
      if (!r) throw new Error(`${selector} not visible`);
      return { x: r.x + r.w / 2, y: r.y + r.h / 2 };
    };

    // A selected track and its action bar.
    const name = await tag(".lt-track-header .lt-track-title-row strong", "phone-track");
    const n = await centre(name);
    await tap(n.x, n.y);
    const bar = ".lt-mobile-selection-actions";
    await annotatedShot("track-selected", [
      { selector: ".lt-track-header.is-selected", n: 1 },
      { selector: `${bar} .lt-mobile-selection-actions-title`, n: 2, badge: "above" },
      { selector: `${bar} .lt-mobile-selection-action`, nth: 0, n: 3, badge: "above" },
      { selector: `${bar} button[aria-label="${L("Más acciones")}"]`, n: 4, badge: "above" },
      { selector: `${bar} button[aria-label="${L("Mezcla")}"]`, n: 5, badge: "above" },
      { selector: `${bar} button[aria-label="${L("Seleccionar por área")}"]`, n: 6, badge: "above" },
      { selector: `${bar} button[aria-label="${L("Quitar selección")}"]`, n: 7, badge: "above" },
      { selector: `${bar} button[aria-label="${L("Ocultar acciones")}"]`, n: 8, badge: "above" },
    ]);
    await (await $(`${bar} button[aria-label="${L("Mezcla")}"]`)).click();
    await browser.pause(800);
    await annotatedShot("track-mix", [{ selector: ".lt-mobile-selection-mix", pad: 2 }], { style: "spotlight" });
    await (await $(`${bar} button[aria-label="${L("Mezcla")}"]`)).click();
    await browser.pause(500);
    await (await $(`${bar} button[aria-label="${L("Quitar selección")}"]`)).click();
    await browser.pause(800);

    // A selected clip.
    const row = await rectOf(".lt-track-header");
    const song = await rectOf(".lt-region-hotspot");
    if (!row || !song) throw new Error("no row/song on the phone screen");
    await tap(song.x + song.w * 0.4, row.y + row.h / 2);
    await annotatedShot("clip-selected", [{ selector: ".lt-mobile-selection-actions", pad: 2 }], { style: "spotlight" });
    await (await $(`${bar} button[aria-label="${L("Quitar selección")}"]`)).click().catch(() => undefined);
    shotDir = outDir;
  });
});
