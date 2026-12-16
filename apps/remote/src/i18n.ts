/**
 * The remote's texts: one JSON per language in `./locales/`, edited from
 * Weblate (docs/TRANSLATING.md). A new `<code>.json` is picked up on its own;
 * anything it leaves out or empty comes from English.
 */
import {
  browserLanguagePreferences,
  collectLocales,
  pickLanguage,
  sortLanguages,
  withFallback,
} from "@libretracks/shared/i18n/locales";
import en from "./locales/en.json";

export type RemoteStrings = typeof en;

/** A BCP 47 code with a file in `./locales/` (`en`, `es`, `pt-BR`...). */
export type RemoteLanguage = string;

const TRANSLATIONS = collectLocales<RemoteStrings>(
  import.meta.glob("./locales/*.json", { eager: true }),
);

export const REMOTE_LANGUAGES: readonly string[] = sortLanguages(Object.keys(TRANSLATIONS));

function detectLanguage(): RemoteLanguage {
  // Not `document.documentElement.lang`: index.html hardcodes lang="en", which
  // would always win and pin the remote to English.
  return pickLanguage(browserLanguagePreferences(), REMOTE_LANGUAGES);
}

export function getRemoteStrings(): RemoteStrings {
  return withFallback(en, TRANSLATIONS[detectLanguage()]);
}

/** El idioma del remote (para los textos compartidos, como los del EQ). */
export function remoteLanguage(): RemoteLanguage {
  return detectLanguage();
}

/** Every language's texts, for values that must be recognised in any of them. */
export function allRemoteTranslations(): RemoteStrings[] {
  return Object.values(TRANSLATIONS).map((texts) => withFallback(en, texts));
}
