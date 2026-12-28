import { browser, expect } from "@wdio/globals";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import AppPage from "../pageobjects/app.page.js";
import { removeWorkDir } from "../utils/workdir.js";
import { TONE_FREQUENCY_HZ, writeToneWav } from "./session/support.js";

/**
 * Volumes you can hear: the one of a single clip, and the one an automation
 * cue gives to the whole song. Both are measured on the engine's final output,
 * playing a steady tone, so the level only moves when they move it.
 */

async function invoke<T = unknown>(cmd: string, args: Record<string, unknown>): Promise<T> {
  const result = (await browser.executeAsync(
    (c: string, a: Record<string, unknown>, done: (v: unknown) => void) => {
      const w = window as unknown as {
        __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> };
      };
      w.__TAURI_INTERNALS__.invoke(c, a).then(done, (e) => done({ __error: String(e) }));
    },
    cmd,
    args,
  )) as T & { __error?: string };
  if (result && result.__error) throw new Error(`${cmd}: ${result.__error}`);
  return result;
}

/** How loud the test tone is in the last `ms` the engine sent out. Only the
 * tone: the click follows the user's own settings and may be on. */
async function outputLevel(ms = 60): Promise<number> {
  const capture = await AppPage.audioOutputCapture();
  const channel = capture.left.length >= capture.right.length ? capture.left : capture.right;
  const tail = channel.slice(-Math.round((capture.sampleRate * ms) / 1000));
  if (tail.length === 0) return 0;
  const w = (2 * Math.PI * TONE_FREQUENCY_HZ) / capture.sampleRate;
  let re = 0;
  let im = 0;
  tail.forEach((sample, i) => {
    re += sample * Math.cos(w * i);
    im += sample * Math.sin(w * i);
  });
  return (2 * Math.hypot(re, im)) / tail.length;
}

async function stop() {
  if ((await AppPage.transportSnapshot()).playbackState === "stopped") return;
  await (await AppPage.stopButton).click();
  await browser.waitUntil(
    async () => (await AppPage.transportSnapshot()).playbackState === "stopped",
    { timeoutMsg: "Engine did not stop" },
  );
}

describe("Clip volume and song volume automation (isolated session)", () => {
  let workDir = "";
  let clipId = "";
  let trackId = "";

  const playFromStart = async () => {
    await (await AppPage.playButton).click();
    await AppPage.waitForTrackSignal(trackId);
  };

  before(async () => {
    await AppPage.waitUntilBooted();
    await AppPage.resetShell();
    workDir = mkdtempSync(path.join(tmpdir(), "lt-e2e-volume-"));
    const tone = path.join(workDir, "e2e-tone.wav");
    writeToneWav(tone, 12);
    await AppPage.createSession("E2E Volume Session", workDir);
    [clipId] = await AppPage.createAudioTracksWithClips([
      { trackName: "E2E Volume Track", filePath: tone, timelineStartSeconds: 0 },
    ]);
    const song = await AppPage.songView();
    trackId = song!.clips.find((c) => c.id === clipId)!.trackId;
  });

  after(async () => {
    await stop();
    removeWorkDir(workDir);
  });

  it("changes a clip's volume while it plays, and one undo brings it back", async () => {
    await playFromStart();
    await browser.pause(500);
    const before = await outputLevel();
    expect(before).toBeGreaterThan(0.001);

    // The fader on the move: heard, not saved.
    await invoke("update_live_clip_gain", { clipIds: [clipId], gain: 0.5 });
    await browser.pause(500);
    const moving = await outputLevel();
    expect(moving / before).toBeGreaterThan(0.45);
    expect(moving / before).toBeLessThan(0.55);
    const unsaved = (await AppPage.songView()) as unknown as { clips: Array<{ gain?: number }> };
    expect(unsaved.clips[0]!.gain ?? 1).toBe(1);

    await invoke("update_clip_gain", { clipIds: [clipId], gain: 0.25 });
    await browser.pause(700);
    const quiet = await outputLevel();
    console.log(`[volume] clip: ${before.toFixed(4)} -> ${quiet.toFixed(4)}`);
    expect(quiet / before).toBeGreaterThan(0.2);
    expect(quiet / before).toBeLessThan(0.3);

    await AppPage.undoAction();
    await browser.pause(700);
    const back = await outputLevel();
    expect(back / before).toBeGreaterThan(0.9);
    await stop();
  });

  it("walks the song volume to the cue's value without steps", async () => {
    await invoke("add_automation_track", { afterTrackId: null }).catch(() => undefined);
    await invoke("upsert_automation_cue", {
      cue: {
        id: "e2e-song-volume",
        name: "Song down",
        atSeconds: 2,
        enabled: true,
        actions: [{ type: "setSongVolume", volume: 0.25, rampSeconds: 3 }],
      },
    });

    await playFromStart();
    const samples: Array<[number, number]> = [];
    const started = Date.now();
    while (Date.now() - started < 7500) {
      const at = (await AppPage.transportSnapshot()).positionSeconds;
      samples.push([at, await outputLevel()]);
      await browser.pause(60);
    }
    await stop();
    console.log(`[volume] song: ${samples.map(([t, v]) => `${t.toFixed(2)}:${v.toFixed(3)}`).join(" ")}`);

    const mean = (from: number, to: number) => {
      const hits = samples.filter(([t]) => t >= from && t < to).map(([, v]) => v);
      expect(hits.length).toBeGreaterThan(0);
      return hits.reduce((a, b) => a + b, 0) / hits.length;
    };
    const full = mean(0.5, 1.8);
    expect(mean(3.2, 3.8) / full).toBeGreaterThan(0.45);
    expect(mean(3.2, 3.8) / full).toBeLessThan(0.85);
    expect(mean(5.8, 7) / full).toBeGreaterThan(0.2);
    expect(mean(5.8, 7) / full).toBeLessThan(0.3);

    // The song's own fader knows where the cue left it.
    const song = (await AppPage.songView()) as unknown as {
      regions: Array<{ master: { gain: number } }>;
    };
    expect(song.regions[0]!.master.gain).toBeCloseTo(0.25, 3);
  });
});
