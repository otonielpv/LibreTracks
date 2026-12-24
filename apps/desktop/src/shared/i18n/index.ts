import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { isTauriApp, setUiLanguage } from "@libretracks/shared/desktopApi";
import {
  browserLanguagePreferences,
  pickLanguage,
  SOURCE_LANGUAGE,
} from "@libretracks/shared/i18n/locales";

import type { LanguageTextPack } from "@libretracks/shared/models";

import { AVAILABLE_LANGUAGES, LOCALES, setDownloadedLocales } from "./resources";

export { AVAILABLE_LANGUAGES } from "./resources";

/** A BCP 47 code (`en`, `es`, `pt-BR`...), bundled or downloaded. */
export type AppLanguage = string;

export function getSystemLanguage(): AppLanguage {
  return pickLanguage(browserLanguagePreferences(), AVAILABLE_LANGUAGES);
}

/** The language to show for a saved setting: its closest available match, or the system one. */
export function resolveSettingsLanguage(locale: string | null | undefined): AppLanguage {
  return locale ? pickLanguage([locale], AVAILABLE_LANGUAGES) : getSystemLanguage();
}

void i18n
  .use(initReactI18next)
  .init({
    resources: Object.fromEntries(
      Object.entries(LOCALES).map(([code, messages]) => [code, { translation: messages }]),
    ),
    lng: getSystemLanguage(),
    fallbackLng: SOURCE_LANGUAGE,
    // Weblate leaves untranslated strings empty: show the English one.
    returnEmptyString: false,
    interpolation: {
      escapeValue: false,
    },
  });

// The backend names auto-created songs and sessions ("Canción 1") in the
// language on screen, which it cannot work out alone while the user follows
// the system language: tell it now and on every change.
function reportUiLanguage(language: string) {
  if (!isTauriApp) return;
  void setUiLanguage(language).catch(() => undefined);
}
i18n.on("languageChanged", reportUiLanguage);
reportUiLanguage(i18n.language || getSystemLanguage());

/**
 * Offers `packs` as the downloaded languages. The screen is repainted only if
 * the language on it is one of those that changed.
 */
export async function applyDownloadedLocales(
  packs: readonly LanguageTextPack[],
  preferred?: string | null,
): Promise<void> {
  const { added, removed } = setDownloadedLocales(packs);
  for (const code of added) i18n.addResourceBundle(code, "translation", LOCALES[code]);
  for (const code of removed) i18n.removeResourceBundle(code, "translation");
  const next = resolveSettingsLanguage(preferred);
  if (next !== i18n.language || added.includes(next)) await i18n.changeLanguage(next);
}

export default i18n;
