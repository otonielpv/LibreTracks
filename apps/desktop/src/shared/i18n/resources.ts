/**
 * The app's translations: one JSON per language in `src/locales/`, edited
 * from Weblate (docs/TRANSLATING.md). Only the bundled ones are built in; the
 * others are downloaded and join them here. English is the source and fallback.
 */
import type { LanguageTextPack } from "@libretracks/shared/models";
import { EQ_TEXTS, setEqTexts } from "@libretracks/shared/eq/eqTexts";
import { collectLocales, SOURCE_LANGUAGE, sortLanguages } from "@libretracks/shared/i18n/locales";
import enApp from "../../locales/en.json";

export type Messages = typeof enApp & { eq: (typeof EQ_TEXTS)[string] };

const appLocales = collectLocales<typeof enApp>(
  import.meta.glob("../../locales/{en,es,pt-BR}.json", { eager: true }),
);

/** Every language's messages, keyed by BCP 47 code (`en`, `es`, `pt-BR`...). */
export const LOCALES: Record<string, Messages> = Object.fromEntries(
  Object.entries(appLocales).map(([code, messages]) => [
    code,
    { ...messages, eq: EQ_TEXTS[code] ?? EQ_TEXTS[SOURCE_LANGUAGE] },
  ]),
);

const languages = sortLanguages(Object.keys(LOCALES));

/**
 * The source language first, then the rest alphabetically. The same array
 * always: `setDownloadedLocales` changes its contents.
 */
export const AVAILABLE_LANGUAGES: readonly string[] = languages;

const bundled: ReadonlySet<string> = new Set(languages);
let version = 0;

/** Grows when a language is added or removed, for whoever caches LOCALES. */
export function localesVersion(): number {
  return version;
}

/**
 * Makes `packs` the downloaded languages and returns the codes that came
 * (or were updated) and went. A bundled language is never replaced.
 */
export function setDownloadedLocales(packs: readonly LanguageTextPack[]) {
  const valid = packs.filter((pack) => pack.code && pack.app && !bundled.has(pack.code));
  const removed = languages.filter(
    (code) => !bundled.has(code) && !valid.some((pack) => pack.code === code),
  );
  for (const code of removed) {
    delete LOCALES[code];
    setEqTexts(code, null);
  }
  for (const pack of valid) {
    setEqTexts(pack.code, pack.eq ?? {});
    LOCALES[pack.code] = { ...(pack.app as typeof enApp), eq: EQ_TEXTS[pack.code] };
  }
  languages.splice(0, languages.length, ...sortLanguages(Object.keys(LOCALES)));
  version += 1;
  return { added: valid.map((pack) => pack.code), removed };
}
