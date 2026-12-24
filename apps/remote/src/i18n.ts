/**
 * The remote's texts: one JSON per language in `./locales/`, edited from
 * Weblate (docs/TRANSLATING.md). The bundled ones are here; those downloaded
 * in the app arrive from its server (`loadDownloadedLanguages`). Anything a
 * translation leaves out or empty comes from English.
 */
import { setEqTexts } from "@libretracks/shared/eq/eqTexts";
import {
  browserLanguagePreferences,
  collectLocales,
  pickLanguage,
  sortLanguages,
  voiceLanguageOptions,
  withFallback,
  type VoiceLanguageOption,
} from "@libretracks/shared/i18n/locales";
import en from "./locales/en.json";

export type RemoteStrings = typeof en;

/** A BCP 47 code (`en`, `es`, `pt-BR`...), bundled or downloaded. */
export type RemoteLanguage = string;

const TRANSLATIONS = collectLocales<RemoteStrings>(
  import.meta.glob("./locales/{en,es,pt-BR}.json", { eager: true }),
);

let downloadedVoices: string[] = [];

export type DownloadedLanguages = {
  languages?: { code: string; remote?: unknown; eq?: unknown }[];
  voices?: string[];
};

export function registerDownloadedLanguages(downloaded: DownloadedLanguages): void {
  for (const { code, remote, eq } of downloaded.languages ?? []) {
    if (!code || code in TRANSLATIONS) continue;
    TRANSLATIONS[code] = withFallback(en, remote);
    setEqTexts(code, eq ?? {});
  }
  downloadedVoices = downloaded.voices ?? [];
}

/**
 * Asks the app for its downloaded languages. Must finish before `App` is
 * imported (its modules read their texts once, when they load), so it never
 * waits long: without an answer the bundled languages are enough.
 */
export async function loadDownloadedLanguages(timeoutMs = 1500): Promise<void> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch("/api/languages", { signal: controller.signal });
    if (response.ok) registerDownloadedLanguages((await response.json()) as DownloadedLanguages);
  } catch {
    // An older app, or no answer: bundled languages only.
  } finally {
    clearTimeout(timer);
  }
}

/** The voices the app can speak, plus the one in use. */
export function remoteVoiceLanguageOptions(current: string): VoiceLanguageOption[] {
  return voiceLanguageOptions(downloadedVoices, current);
}

function detectLanguage(): RemoteLanguage {
  // Not `document.documentElement.lang`: index.html hardcodes lang="en", which
  // would always win and pin the remote to English.
  return pickLanguage(browserLanguagePreferences(), sortLanguages(Object.keys(TRANSLATIONS)));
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
