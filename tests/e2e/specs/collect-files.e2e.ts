import { $, $$, browser, expect } from "@wdio/globals";
import { existsSync, mkdtempSync, unlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import AppPage from "../pageobjects/app.page.js";
import { removeWorkDir } from "../utils/workdir.js";
import { writeToneWav } from "./session/support.js";

/**
 * "Recopilar archivos en la sesión", driven through the real File menu.
 *
 * Desktop imports by reference, so a clip can point at audio outside the
 * session folder (an external drive in the field report that prompted this).
 * Collecting copies that audio into the session and repoints the clip; after
 * that the original can disappear and the session still plays.
 *
 *   1. a clip points at a WAV in a folder OUTSIDE the session,
 *   2. File > "Recopilar archivos en la sesión…" > Recopilar,
 *   3. the clip now points inside the session and the copy exists,
 *   4. deleting the original does not make the clip missing.
 */
describe("Collect files into the session (isolated session)", () => {
  let sessionParentDir = "";
  let externalDir = "";

  before(async () => {
    await AppPage.waitUntilBooted();
    await AppPage.resetShell();
    sessionParentDir = mkdtempSync(path.join(tmpdir(), "lt-e2e-collect-"));
    externalDir = mkdtempSync(path.join(tmpdir(), "lt-e2e-collect-external-"));
    await AppPage.createSession("E2E Collect Session", sessionParentDir);
  });

  after(async () => {
    await AppPage.resetShell();
    removeWorkDir(sessionParentDir);
    removeWorkDir(externalDir);
  });

  it("copies external audio into the session and repoints the clip", async () => {
    const externalWav = path.join(externalDir, "Bajo externo.wav");
    writeToneWav(externalWav);
    const [clipId] = await AppPage.createAudioTracksWithClips([
      { trackName: "E2E Collect Track", filePath: externalWav, timelineStartSeconds: 2 },
    ]);
    if (!clipId) {
      throw new Error("The clip pointing at the external WAV was not created");
    }
    const before = (await AppPage.songView())?.clips.find((clip) => clip.id === clipId);
    expect(before?.filePath.replace(/\\/g, "/")).toBe(externalWav.replace(/\\/g, "/"));

    await (await $('[data-lt-tour="topbar-file-menu"] .lt-top-menu-trigger')).click();
    // «Herramientas» es un submenú lateral: sus botones no tienen texto hasta
    // que se muestra, así que se pasa el ratón por encima antes de leerlos.
    await (
      await $("//div[contains(@class,'lt-top-menu-subwrap')]/button[contains(.,'Herramientas')]")
    ).moveTo();
    const items = await $$(".lt-top-menu-dropdown button");
    let collectItem: WebdriverIO.Element | null = null;
    for (const item of items) {
      if ((await item.getText()).includes("Recopilar archivos")) {
        collectItem = item;
        break;
      }
    }
    if (!collectItem) {
      throw new Error("The File menu has no 'Recopilar archivos en la sesión' item");
    }
    await collectItem.click();

    const dialog = await $('[aria-labelledby="lt-collect-files-title"]');
    await dialog.waitForDisplayed({ timeout: 15_000 });
    const collectButton = await dialog.$("button.is-primary");
    await browser.waitUntil(async () => (await collectButton.getText()) === "Recopilar", {
      timeout: 15_000,
      timeoutMsg: "The summary never offered to collect",
    });
    expect(await dialog.getText()).toContain("1 de audio y 0 de vídeo");
    await collectButton.click();

    await browser.waitUntil(
      async () => {
        const clip = (await AppPage.songView())?.clips.find((candidate) => candidate.id === clipId);
        return clip?.filePath.startsWith("audio/") ?? false;
      },
      { timeout: 60_000, timeoutMsg: "The clip was not repointed into the session" },
    );
    const after = (await AppPage.songView())?.clips.find((clip) => clip.id === clipId);
    const songFile = (await AppPage.transportSnapshot()).songFilePath;
    if (!after || !songFile) {
      throw new Error("Lost the clip or the session path after collecting");
    }
    const copy = path.join(path.dirname(songFile), after.filePath);
    expect(existsSync(copy)).toBe(true);
    expect(existsSync(externalWav)).toBe(true);
    expect(await dialog.getText()).toContain("Listo: 1 archivo copiado");

    unlinkSync(externalWav);
    await browser.pause(500);
    const stillThere = (await AppPage.songView())?.clips.find((clip) => clip.id === clipId);
    expect(stillThere?.isMissing).toBe(false);

    await (await dialog.$("button.is-primary")).click();
  });
});
