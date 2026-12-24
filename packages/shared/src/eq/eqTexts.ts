/// <reference types="vite/client" />
/**
 * Textos del ecualizador (plan track-eq-2, E6): una sola fuente para el
 * escritorio (que los mete en su i18n como `eq`) y el remote (que no usa
 * react-i18next y los lee con `eqTranslator`). Viven en `locales/<idioma>.json`
 * para que se traduzcan desde Weblate (docs/TRANSLATING.md).
 */
import { collectLocales, SOURCE_LANGUAGE, withFallback } from "../i18n/locales";
import en from "./locales/en.json";

export type EqTexts = typeof en;

const translations = collectLocales<EqTexts>(
  import.meta.glob("./locales/{en,es,pt-BR}.json", { eager: true }),
);

/** Cada idioma con lo que le falte rellenado desde el inglés. */
export const EQ_TEXTS: Record<string, EqTexts> = Object.fromEntries(
  Object.entries(translations).map(([code, texts]) => [code, withFallback(en, texts)]),
);

/** Los textos de un idioma descargado; `null` lo quita. */
export function setEqTexts(code: string, texts: unknown): void {
  if (texts === null) delete EQ_TEXTS[code];
  else EQ_TEXTS[code] = withFallback(en, texts);
}

export type EqLanguage = string;

/**
 * Un `t` para claves `eq.*` con `{{var}}`, como el de i18next. Lo que no
 * existe se devuelve tal cual (o `defaultValue`).
 */
export function eqTranslator(language: EqLanguage) {
  const texts = { eq: EQ_TEXTS[language] ?? EQ_TEXTS[SOURCE_LANGUAGE] } as Record<string, unknown>;
  return (key: string, options?: Record<string, unknown>): string => {
    let node: unknown = texts;
    for (const part of key.split(".")) {
      node = node && typeof node === "object" ? (node as Record<string, unknown>)[part] : undefined;
    }
    const template =
      typeof node === "string"
        ? node
        : typeof options?.defaultValue === "string"
          ? options.defaultValue
          : key;
    return template.replace(/\{\{(\w+)\}\}/g, (_match, name: string) =>
      options && name in options ? String(options[name]) : "",
    );
  };
}
