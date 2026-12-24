/**
 * Helpers shared by every translated surface (desktop, remote, EQ texts).
 *
 * Translations live as one JSON file per language (`locales/<code>.json`,
 * BCP 47 codes such as `pt-BR`) so Weblate can edit them from the web.
 * English is the source and the fallback for any missing string.
 *
 * The apps ship only `BUNDLED_LANGUAGES`; the rest are downloaded from the
 * `libretracks-languages` repo (docs/TRANSLATING.md).
 */

export const SOURCE_LANGUAGE = "en";

/**
 * The languages inside the app. `import.meta.glob` needs a literal, so the
 * three globs (desktop, remote, EQ) and `build.rs` repeat this list;
 * `localeFiles.test.ts` checks that they agree.
 */
export const BUNDLED_LANGUAGES: readonly string[] = ["en", "es", "pt-BR"];

/** The voice-guide recordings inside the app (`resources/voices`). */
export const BUNDLED_VOICE_LANGUAGES = [
  { value: "es", label: "Español" },
  { value: "en", label: "English" },
  { value: "pt", label: "Português" },
] as const;

export type VoiceLanguageOption = { value: string; label: string };

/**
 * What a voice-guide language selector offers: the bundled voices, the
 * downloaded ones and, if it is neither, the one in use.
 */
export function voiceLanguageOptions(
  downloaded: readonly string[],
  current?: string | null,
): VoiceLanguageOption[] {
  const options: VoiceLanguageOption[] = [...BUNDLED_VOICE_LANGUAGES];
  for (const code of [...downloaded, current]) {
    if (code && !options.some((option) => option.value === code)) {
      options.push({ value: code, label: languageDisplayName(code) });
    }
  }
  return options;
}

type JsonModule = { default: unknown } | unknown;

/**
 * Turns the result of `import.meta.glob("./locales/*.json", { eager: true })`
 * into `{ en: {...}, es: {...}, "pt-BR": {...} }`.
 */
export function collectLocales<T>(modules: Record<string, JsonModule>): Record<string, T> {
  const locales: Record<string, T> = {};
  for (const [path, module] of Object.entries(modules)) {
    const code = path.split("/").pop()?.replace(/\.json$/, "");
    if (!code) continue;
    const data =
      module && typeof module === "object" && "default" in module
        ? (module as { default: unknown }).default
        : module;
    locales[code] = data as T;
  }
  return locales;
}

/** Available codes, the source language first and the rest alphabetically. */
export function sortLanguages(codes: Iterable<string>): string[] {
  return [...codes].sort((left, right) => {
    if (left === SOURCE_LANGUAGE) return -1;
    if (right === SOURCE_LANGUAGE) return 1;
    return left.localeCompare(right);
  });
}

/**
 * The best available language for a list of user preferences
 * (`navigator.languages`), in their order: for each one an exact match
 * (`pt-BR`), else the same base language (`pt-PT` → `pt-BR`, `es-MX` → `es`).
 * The source language when nothing matches.
 */
export function pickLanguage(
  preferences: readonly string[],
  available: readonly string[],
): string {
  const byLower = new Map(available.map((code) => [code.toLowerCase(), code]));
  for (const preference of preferences) {
    const wanted = preference.trim().toLowerCase().replace(/_/g, "-");
    if (!wanted) continue;
    const exact = byLower.get(wanted);
    if (exact) return exact;
    const base = wanted.split("-")[0];
    const sameBase =
      byLower.get(base) ?? available.find((code) => code.toLowerCase().split("-")[0] === base);
    if (sameBase) return sameBase;
  }
  return SOURCE_LANGUAGE;
}

/** The browser's language preferences, most preferred first. */
export function browserLanguagePreferences(): string[] {
  if (typeof navigator === "undefined") return [];
  const list = Array.isArray(navigator.languages) ? [...navigator.languages] : [];
  if (navigator.language) list.push(navigator.language);
  return list;
}

/**
 * A language's name written in that same language ("Español",
 * "Português (Brasil)"), so anyone can find their own in a list.
 */
export function languageDisplayName(code: string): string {
  try {
    const name = new Intl.DisplayNames([code], { type: "language" }).of(code);
    if (name && name !== code) {
      return name.charAt(0).toLocaleUpperCase(code) + name.slice(1);
    }
  } catch {
    // Old WebViews without Intl.DisplayNames: show the code.
  }
  return code;
}

/**
 * `translation` over `source`, key by key: anything missing or empty in the
 * translation (Weblate leaves untranslated strings empty) comes from the
 * source. For surfaces without i18next's own fallback.
 */
export function withFallback<T>(source: T, translation: unknown): T {
  if (typeof source === "string") {
    return (typeof translation === "string" && translation !== "" ? translation : source) as T;
  }
  if (!source || typeof source !== "object") return source;
  const result: Record<string, unknown> = {};
  const other =
    translation && typeof translation === "object" ? (translation as Record<string, unknown>) : {};
  for (const [key, value] of Object.entries(source as Record<string, unknown>)) {
    result[key] = withFallback(value, other[key]);
  }
  return result as T;
}
