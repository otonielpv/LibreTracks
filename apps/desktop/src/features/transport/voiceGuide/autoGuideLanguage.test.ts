import { describe, expect, it } from "vitest";
import { DEFAULT_APP_SETTINGS, normalizeAppSettings } from "@libretracks/shared/models";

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

  it("leaves alone settings saved before the field existed", () => {
    const old = normalizeAppSettings({ ...DEFAULT_APP_SETTINGS, locale: "en" });
    expect(old.voiceGuideLanguage).toBe("es");
    expect(pendingAutoGuideLanguage(old)).toBeNull();
  });
});
