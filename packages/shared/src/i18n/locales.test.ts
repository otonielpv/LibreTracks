import { describe, expect, it } from "vitest";

import { collectLocales, pickLanguage, sortLanguages, withFallback } from "./locales";

describe("collectLocales", () => {
  it("keys each module by its file name, with or without a default export", () => {
    const locales = collectLocales({
      "./locales/en.json": { default: { a: "A" } },
      "./locales/pt-BR.json": { a: "Á" },
    });
    expect(locales).toEqual({ en: { a: "A" }, "pt-BR": { a: "Á" } });
  });
});

describe("sortLanguages", () => {
  it("puts the source language first", () => {
    expect(sortLanguages(["pt-BR", "es", "en", "de"])).toEqual(["en", "de", "es", "pt-BR"]);
  });
});

describe("pickLanguage", () => {
  const available = ["en", "es", "pt-BR"];

  it("matches exactly, ignoring case and underscores", () => {
    expect(pickLanguage(["PT_br"], available)).toBe("pt-BR");
  });

  it("falls back to the same base language", () => {
    expect(pickLanguage(["es-419"], available)).toBe("es");
    expect(pickLanguage(["pt-PT"], available)).toBe("pt-BR");
  });

  it("follows the preference order", () => {
    expect(pickLanguage(["en-US", "es"], available)).toBe("en");
    expect(pickLanguage(["fr-FR", "es"], available)).toBe("es");
  });

  it("uses English when nothing matches", () => {
    expect(pickLanguage(["fr", "de"], available)).toBe("en");
    expect(pickLanguage([], available)).toBe("en");
  });
});

describe("withFallback", () => {
  const source = { a: "A", nested: { b: "B", c: "C" } };

  it("fills missing and empty strings from the source", () => {
    expect(withFallback(source, { a: "", nested: { b: "Bê" } })).toEqual({
      a: "A",
      nested: { b: "Bê", c: "C" },
    });
  });

  it("drops keys the source does not have", () => {
    expect(withFallback(source, { a: "Á", stray: "x" })).toEqual({
      a: "Á",
      nested: { b: "B", c: "C" },
    });
  });

  it("returns the source when there is no translation", () => {
    expect(withFallback(source, undefined)).toEqual(source);
  });
});
