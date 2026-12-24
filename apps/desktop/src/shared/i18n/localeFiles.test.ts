/**
 * Guards the translation files Weblate edits (docs/TRANSLATING.md).
 *
 * English is the source. Spanish is maintained in the repo and must have
 * exactly its keys. Any other language may be partial (the rest falls back to
 * English) but may not invent keys or placeholders the code never fills.
 */
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { BUNDLED_LANGUAGES } from "@libretracks/shared/i18n/locales";

const REPO = resolve(__dirname, "../../../../..");

const COMPONENTS = {
  app: "apps/desktop/src/locales",
  remote: "apps/remote/src/locales",
  eq: "packages/shared/src/eq/locales",
} as const;

const PLURAL_SUFFIX = /_(zero|one|two|few|many|other)$/;
const PLACEHOLDER = /\{\{\s*([\w.]+)\s*\}\}/g;

function flatten(value: unknown, prefix = "", out: Record<string, unknown> = {}) {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    for (const [key, child] of Object.entries(value)) {
      flatten(child, prefix ? `${prefix}.${key}` : key, out);
    }
  } else {
    out[prefix] = value;
  }
  return out;
}

function placeholders(text: string): Set<string> {
  return new Set([...text.matchAll(PLACEHOLDER)].map((match) => match[1]));
}

function loadComponent(dir: string): Record<string, Record<string, unknown>> {
  const files = readdirSync(join(REPO, dir)).filter((name) => name.endsWith(".json"));
  return Object.fromEntries(
    files.map((name) => [
      name.replace(/\.json$/, ""),
      flatten(JSON.parse(readFileSync(join(REPO, dir, name), "utf8"))),
    ]),
  );
}

/** The English key a translated key stands for: itself, or its plural form. */
function sourceKeyFor(key: string, source: Record<string, unknown>): string | null {
  if (key in source) return key;
  if (PLURAL_SUFFIX.test(key)) {
    const other = key.replace(PLURAL_SUFFIX, "_other");
    if (other in source) return other;
  }
  return null;
}

function sourceFiles(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, name.name);
    if (name.isDirectory()) {
      if (name.name !== "node_modules" && name.name !== "locales") sourceFiles(path, out);
    } else if (/\.tsx?$/.test(name.name) && !/\.(test|spec)\.|\.d\.ts$/.test(name.name)) {
      out.push(path);
    }
  }
  return out;
}

// `import.meta.glob` and build.rs cannot read BUNDLED_LANGUAGES: they repeat it.
describe("bundled languages", () => {
  it("are the same list everywhere, with a file in every component", () => {
    const glob = `locales/{${BUNDLED_LANGUAGES.join(",")}}.json`;
    for (const file of [
      "apps/desktop/src/shared/i18n/resources.ts",
      "apps/remote/src/i18n.ts",
      "packages/shared/src/eq/eqTexts.ts",
    ]) {
      expect(readFileSync(join(REPO, file), "utf8"), file).toContain(glob);
    }
    const rust = `[${BUNDLED_LANGUAGES.map((code) => `"${code}"`).join(", ")}]`;
    expect(readFileSync(join(REPO, "apps/desktop/src-tauri/build.rs"), "utf8")).toContain(rust);
    for (const dir of Object.values(COMPONENTS)) {
      expect(Object.keys(loadComponent(dir))).toEqual(expect.arrayContaining([...BUNDLED_LANGUAGES]));
    }
  });
});

describe("keys used in the code", () => {
  // A key missing from en.json shows its Spanish `defaultValue` (or the raw
  // key) in every language, so every literal `t("a.b")` must exist there.
  it("exist in the English app file", () => {
    const english = loadComponent(COMPONENTS.app).en;
    const eq = loadComponent(COMPONENTS.eq).en;
    const known = new Set([
      ...Object.keys(english),
      ...Object.keys(eq).map((key) => `eq.${key}`),
    ]);
    const prefixes = new Set(
      [...known].flatMap((key) =>
        key.split(".").slice(0, -1).map((_, i, parts) => parts.slice(0, i + 1).join(".")),
      ),
    );
    const exists = (key: string) =>
      known.has(key) || known.has(`${key}_other`) || prefixes.has(key);

    const missing: string[] = [];
    for (const dir of ["apps/desktop/src", "packages/shared/src"]) {
      for (const file of sourceFiles(join(REPO, dir))) {
        const source = readFileSync(file, "utf8");
        for (const match of source.matchAll(/\bt\(\s*["'`]([a-zA-Z]\w*(?:\.\w+)+)["'`]/g)) {
          if (!exists(match[1])) {
            const line = source.slice(0, match.index).split("\n").length;
            missing.push(`${file.slice(REPO.length + 1)}:${line} ${match[1]}`);
          }
        }
      }
    }
    expect(missing).toEqual([]);
  });
});

describe.each(Object.entries(COMPONENTS))("%s translations", (_name, dir) => {
  const locales = loadComponent(dir);
  const source = locales.en;

  it("has the English source and the Spanish translation", () => {
    expect(source).toBeDefined();
    expect(locales.es).toBeDefined();
  });

  it("names every file with a BCP 47 code (en, es, pt-BR)", () => {
    for (const code of Object.keys(locales)) {
      expect(code).toMatch(/^[a-z]{2,3}(-[A-Z][a-z]{3})?(-([A-Z]{2}|\d{3}))?$/);
    }
  });

  it("keeps only strings as values", () => {
    for (const [code, messages] of Object.entries(locales)) {
      for (const [key, value] of Object.entries(messages)) {
        expect(typeof value, `${code}: ${key}`).toBe("string");
      }
    }
  });

  it("keeps Spanish complete: exactly the English keys", () => {
    const englishKeys = Object.keys(source).filter((key) => !PLURAL_SUFFIX.test(key));
    const spanishKeys = Object.keys(locales.es).filter((key) => !PLURAL_SUFFIX.test(key));
    expect(spanishKeys.sort()).toEqual(englishKeys.sort());
    for (const key of Object.keys(source).filter((key) => PLURAL_SUFFIX.test(key))) {
      expect(locales.es[key], `es: ${key}`).toBeDefined();
    }
  });

  // Weblate (i18next v4) asks for every CLDR form of the language: Spanish has
  // `many` (1000000 → "many"), and an empty one counts as a failing check there.
  it("gives Spanish every plural form its language uses", () => {
    const categories = new Intl.PluralRules("es").resolvedOptions().pluralCategories;
    for (const key of Object.keys(source).filter((key) => key.endsWith("_other"))) {
      for (const category of categories) {
        const form = key.replace(/_other$/, `_${category}`);
        expect(locales.es[form], `es: ${form}`).toBeDefined();
      }
    }
  });

  it("adds no key the code does not know", () => {
    for (const [code, messages] of Object.entries(locales)) {
      const unknown = Object.keys(messages).filter((key) => !sourceKeyFor(key, source));
      expect(unknown, code).toEqual([]);
    }
  });

  it("uses only placeholders the English text fills", () => {
    for (const [code, messages] of Object.entries(locales)) {
      for (const [key, value] of Object.entries(messages)) {
        const sourceKey = sourceKeyFor(key, source);
        if (!sourceKey || typeof value !== "string") continue;
        const allowed = placeholders(String(source[sourceKey]));
        // Plural forms always get `count`, even when English does not print it.
        if (PLURAL_SUFFIX.test(key)) allowed.add("count");
        const extra = [...placeholders(value)].filter((name) => !allowed.has(name));
        expect(extra, `${code}: ${key}`).toEqual([]);
      }
    }
  });
});
