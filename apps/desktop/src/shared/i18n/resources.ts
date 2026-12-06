/**
 * The app's translations: one JSON per language in `src/locales/`, edited
 * from Weblate (docs/TRANSLATING.md). Dropping a new `<code>.json` there is
 * all it takes to offer a language; English is the source and fallback.
 */
import { EQ_TEXTS } from "@libretracks/shared/eq/eqTexts";
import { collectLocales, SOURCE_LANGUAGE, sortLanguages } from "@libretracks/shared/i18n/locales";
import enApp from "../../locales/en.json";

export type Messages = typeof enApp & { eq: (typeof EQ_TEXTS)[string] };

const appLocales = collectLocales<typeof enApp>(
  import.meta.glob("../../locales/*.json", { eager: true }),
);

/** Every language's messages, keyed by BCP 47 code (`en`, `es`, `pt-BR`...). */
export const LOCALES: Record<string, Messages> = Object.fromEntries(
  Object.entries(appLocales).map(([code, messages]) => [
    code,
    { ...messages, eq: EQ_TEXTS[code] ?? EQ_TEXTS[SOURCE_LANGUAGE] },
  ]),
);

/** The source language first, then the rest alphabetically. */
export const AVAILABLE_LANGUAGES: readonly string[] = sortLanguages(Object.keys(LOCALES));
