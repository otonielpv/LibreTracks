import { describe, expect, it } from "vitest";
import { normalizeAppSettings, DEFAULT_APP_SETTINGS } from "@libretracks/shared/models";
import i18n, { resolveSettingsLanguage } from "./index";

describe("saved language", () => {
  it("survives normalization and switches i18n to Portuguese", async () => {
    const saved = normalizeAppSettings({ ...DEFAULT_APP_SETTINGS, locale: "pt-BR" });
    await i18n.changeLanguage(resolveSettingsLanguage(saved.locale));
    expect(i18n.language).toBe("pt-BR");
    expect(i18n.t("lyrics.song.done")).toBe("Pronto");
    await i18n.changeLanguage("en");
  });

  it("maps a bare base language to the bundled regional file", () => {
    expect(resolveSettingsLanguage("pt")).toBe("pt-BR");
    expect(resolveSettingsLanguage("es-MX")).toBe("es");
    expect(resolveSettingsLanguage("fr")).toBe("en");
  });
});
