import { afterEach, beforeEach, expect, it, vi } from "vitest";

beforeEach(() => {
  vi.resetModules();
  vi.spyOn(navigator, "languages", "get").mockReturnValue(["uk-UA"]);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const answer = (body: unknown) =>
  vi.stubGlobal("fetch", vi.fn(async () => ({ ok: true, json: async () => body })));

it("shows a language downloaded in the app, with English for what it lacks", async () => {
  answer({ languages: [{ code: "uk", remote: { on: "Увімк." }, eq: null }], voices: ["uk"] });
  const i18n = await import("./i18n");
  const english = i18n.getRemoteStrings();
  await i18n.loadDownloadedLanguages();
  expect(i18n.remoteLanguage()).toBe("uk");
  expect(i18n.getRemoteStrings()).toEqual({ ...english, on: "Увімк." });
  expect(i18n.remoteVoiceLanguageOptions("es").map((option) => option.value)).toEqual(["es", "en", "pt", "uk"]);
});

it("keeps the bundled languages when the server does not know the route", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => { throw new Error("offline"); }));
  const i18n = await import("./i18n");
  await i18n.loadDownloadedLanguages();
  expect(i18n.remoteLanguage()).toBe("en");
  // A voice of the running session still shows in the selector.
  expect(i18n.remoteVoiceLanguageOptions("uk").at(-1)?.value).toBe("uk");
});
