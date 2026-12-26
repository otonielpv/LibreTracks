import { describe, expect, it } from "vitest";
import { DEFAULT_APP_SETTINGS, normalizeAppSettings } from "@libretracks/shared/models";

import { setDownloadedLocales } from "../../../shared/i18n/resources";
import { pendingAutoGuideLanguage } from "./autoGuideLanguage";

const fresh = { voiceGuideLanguage: "es", voiceGuideLanguageAuto: "es" };

describe("pendingAutoGuideLanguage", () => {
  it("follows the interface when there is a voice for it", () => {
    expect(pendingAutoGuideLanguage({ ...fresh, locale: "en" })).toBe("en");
    expect(pendingAutoGuideLanguage({ ...fresh, locale: "pt-BR" })).toBe("pt");
  });

  it("speaks English when there is no voice for the interface language", () => {
    expect(pendingAutoGuideLanguage({ ...fresh, locale: "ko" })).toBe("en");
  });

  it("speaks a downloaded voice, and English again without it", () => {
    const settings = { locale: "es-419", voiceGuideLanguage: "en", voiceGuideLanguageAuto: "en" };
    expect(pendingAutoGuideLanguage(settings)).toBe("es");
    // Only an interface language the app has resolves to itself.
    setDownloadedLocales([{ code: "uk", app: {} }]);
    const ukrainian = { ...settings, locale: "uk" };
    expect(pendingAutoGuideLanguage(ukrainian)).toBeNull();
    expect(pendingAutoGuideLanguage(ukrainian, ["uk"])).toBe("uk");
    const speaking = { locale: "uk", voiceGuideLanguage: "uk", voiceGuideLanguageAuto: "uk" };
    expect(pendingAutoGuideLanguage(speaking, ["uk"])).toBeNull();
    expect(pendingAutoGuideLanguage(speaking)).toBe("en");
    setDownloadedLocales([]);
  });

  it("has nothing to change once it matches", () => {
    expect(pendingAutoGuideLanguage({ ...fresh, locale: "es" })).toBeNull();
  });

  it("leaves alone a language somebody picked", () => {
    expect(
      pendingAutoGuideLanguage({
        locale: "en",
        voiceGuideLanguage: "pt",
        voiceGuideLanguageAuto: "en",
      }),
    ).toBeNull();
  });

  it("leaves alone another language in settings saved before the field existed", () => {
    const old = normalizeAppSettings({ ...DEFAULT_APP_SETTINGS, locale: "en" });
    expect(old.voiceGuideLanguage).toBe("es");
    expect(pendingAutoGuideLanguage(old)).toBeNull();
  });

  it("starts following in those settings when both languages already match", () => {
    const old = { voiceGuideLanguageAuto: null };
    expect(pendingAutoGuideLanguage({ ...old, locale: "es", voiceGuideLanguage: "es" })).toBe("es");
    expect(pendingAutoGuideLanguage({ ...old, locale: "pt-BR", voiceGuideLanguage: "pt" })).toBe("pt");
    // English is only the stand-in for Korean here, so it may be a choice.
    expect(pendingAutoGuideLanguage({ ...old, locale: "ko", voiceGuideLanguage: "en" })).toBeNull();
  });
});
