import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { InstalledLanguages, LanguagesCatalog } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  getInstalledLanguages: vi.fn(),
  getLanguagesCatalog: vi.fn(),
  downloadLanguage: vi.fn(),
  deleteLanguage: vi.fn(),
  listenToLanguageDownloadProgress: vi.fn(async () => () => {}),
}));
vi.mock("../transport/desktopApi", () => api);

import i18n, { resolveSettingsLanguage } from "../../shared/i18n";
import { AVAILABLE_LANGUAGES, LOCALES } from "../../shared/i18n/resources";
import { localizedMarkerName } from "../transport/markerNameLocale";
import { isValidVoiceGuideAction } from "../transport/panels/ClickGuideActionEditors";
import { LanguagePacksField } from "./LanguagePacksField";
import { VoiceLanguageHint } from "./VoiceLanguageHint";
import { loadInstalledLanguages } from "./languagePacks";
import { INITIAL_LANGUAGES_STATE, useLanguagesStore } from "./languagesStore";

const NONE: InstalledLanguages = { texts: [], voices: [] };
const UK: InstalledLanguages = {
  texts: [
    {
      code: "uk",
      revision: "1",
      app: {
        languages: { title: "Більше мов", help: "" },
        transport: { markerKind: { chorus: "Приспів" } },
      },
    },
  ],
  voices: ["uk"],
};

const pack = (over = {}) => ({ available: true, installed: false, outdated: false, sizeBytes: 0, ...over });
const catalog = (over = {}, voice = {}): LanguagesCatalog => ({
  offline: false,
  languages: [
    { code: "uk", progress: 92, texts: pack(over), voice: pack({ sizeBytes: 18 * 1024 * 1024, ...voice }) },
  ],
});

beforeEach(async () => {
  vi.clearAllMocks();
  useLanguagesStore.setState(INITIAL_LANGUAGES_STATE);
  api.getInstalledLanguages.mockResolvedValue(NONE);
  await loadInstalledLanguages();
  await i18n.changeLanguage("en");
});

function renderField(selectedLocale = "") {
  const onLocaleChange = vi.fn();
  render(<LanguagePacksField selectedLocale={selectedLocale} onLocaleChange={onLocaleChange} disabled={false} />);
  return onLocaleChange;
}

describe("downloaded languages", () => {
  it("join the bundled ones, with English for what they lack, and leave cleanly", async () => {
    expect(AVAILABLE_LANGUAGES).toEqual(["en", "es", "pt-BR"]);
    expect(localizedMarkerName({ kind: "chorus", name: "Приспів 2" } as never, "en")).toBe("Приспів 2");

    api.getInstalledLanguages.mockResolvedValue(UK);
    await loadInstalledLanguages();
    expect(AVAILABLE_LANGUAGES).toEqual(["en", "es", "pt-BR", "uk"]);
    expect(resolveSettingsLanguage("uk")).toBe("uk");
    await i18n.changeLanguage("uk");
    expect(i18n.t("languages.title")).toBe("Більше мов");
    expect(i18n.t("languages.help")).toBe(i18n.t("languages.help", { lng: "en" }));
    expect(i18n.t("eq.title", { defaultValue: "x" })).toBe(i18n.t("eq.title", { lng: "en", defaultValue: "x" }));
    // Names saved in that language are recognised from now on.
    expect(localizedMarkerName({ kind: "chorus", name: "Приспів 2" } as never, "en")).toBe("Chorus 2");

    api.getInstalledLanguages.mockResolvedValue(NONE);
    await loadInstalledLanguages();
    expect(LOCALES.uk).toBeUndefined();
    expect(i18n.language).not.toBe("uk");
  });

  it("never replace a bundled language", async () => {
    const title = i18n.t("languages.title", { lng: "es" });
    api.getInstalledLanguages.mockResolvedValue({ texts: [{ code: "es", app: {} }], voices: [] });
    await loadInstalledLanguages();
    expect(i18n.t("languages.title", { lng: "es" })).toBe(title);
  });

  it("do not hold the app back when the backend does not answer", async () => {
    api.getInstalledLanguages.mockReturnValue(new Promise(() => {}));
    await loadInstalledLanguages(5);
  });
});

describe("LanguagePacksField", () => {
  it("asks for the list on demand and switches to the texts it downloads", async () => {
    api.getLanguagesCatalog.mockResolvedValueOnce(catalog()).mockResolvedValue(catalog({ installed: true }));
    api.downloadLanguage.mockResolvedValue(UK);
    const onLocaleChange = renderField();
    expect(api.getLanguagesCatalog).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "See languages" }));
    expect(await screen.findByText(/92% translated/)).toBeTruthy();
    expect(screen.getByText(/18 MB/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /^Download App texts/ }));
    await waitFor(() => expect(onLocaleChange).toHaveBeenCalledWith("uk"));
    expect(api.downloadLanguage).toHaveBeenCalledWith("uk", "texts");
    expect(useLanguagesStore.getState().interfaceLanguages).toContain("uk");
  });

  it("downloads a voice without touching the interface language", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog());
    api.downloadLanguage.mockResolvedValue({ texts: [], voices: ["uk"] });
    const onLocaleChange = renderField("es");
    fireEvent.click(screen.getByRole("button", { name: "See languages" }));
    fireEvent.click(await screen.findByRole("button", { name: /^Download Voice guide/ }));
    await waitFor(() => expect(useLanguagesStore.getState().voices).toEqual(["uk"]));
    expect(onLocaleChange).not.toHaveBeenCalled();
  });

  it("goes back to the system language when the one in use is removed", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog({ installed: true, outdated: true }));
    api.deleteLanguage.mockResolvedValue(NONE);
    const onLocaleChange = renderField("uk");
    fireEvent.click(screen.getByRole("button", { name: "See languages" }));
    expect(await screen.findByRole("button", { name: /^Update App texts/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^Remove App texts/ }));
    await waitFor(() => expect(onLocaleChange).toHaveBeenCalledWith(""));
  });

  it("shows a failed download and lets the user try again", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog());
    api.downloadLanguage.mockRejectedValue("download request failed");
    const onLocaleChange = renderField();
    fireEvent.click(screen.getByRole("button", { name: "See languages" }));
    fireEvent.click(await screen.findByRole("button", { name: /^Download App texts/ }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /^Download App texts/ }).disabled).toBe(false);
    expect(onLocaleChange).not.toHaveBeenCalled();
  });
});

describe("voice-guide language", () => {
  it("says when the chosen voice is not on this device", () => {
    render(<VoiceLanguageHint language="uk" />);
    expect(screen.getByRole("status").textContent).toMatch(/speaks in English/);
    act(() => useLanguagesStore.setState({ voices: ["uk"] }));
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("accepts in a cue any language code, installed or not", () => {
    const action = (language: string) => ({ type: "setVoiceGuide", language }) as never;
    expect(isValidVoiceGuideAction(action("pt"))).toBe(true);
    expect(isValidVoiceGuideAction(action("uk"))).toBe(true);
    expect(isValidVoiceGuideAction(action("../uk"))).toBe(false);
  });
});
