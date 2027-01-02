// Run: node --test functions/_language.test.mjs
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { before, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const ORIGIN = "https://libretracks.com";
let onRequest;

before(async () => {
  const outfile = join(mkdtempSync(join(tmpdir(), "language-")), "middleware.mjs");
  await build({ entryPoints: [resolve(import.meta.dirname, "_middleware.ts")], bundle: true, format: "esm", platform: "neutral", outfile, logLevel: "silent" });
  ({ onRequest } = await import(pathToFileURL(outfile).href));
});

const visit = (path, headers = {}, { origin = ORIGIN, method = "GET" } = {}) =>
  onRequest({
    request: new Request(`${origin}${path}`, { method, headers }),
    next: async () => new Response("page"),
  });
const destination = async (...args) => (await visit(...args)).headers.get("Location");

test("the home page goes to the visitor's language", async () => {
  for (const [header, path] of [
    ["es-ES,es;q=0.9,en;q=0.8", "/es/"],
    ["es-MX", "/es/"],
    ["pt-BR,pt;q=0.9", "/pt/"],
    ["ca,es;q=0.9,en;q=0.8", "/es/"],
    ["en;q=0.5, pt;q=0.9", "/pt/"],
  ]) {
    const response = await visit("/", { "Accept-Language": header });
    assert.equal(response.status, 302, header);
    assert.equal(response.headers.get("Location"), `${ORIGIN}${path}`, header);
    assert.equal(response.headers.get("Cache-Control"), "no-store");
  }
});

test("English, untranslated or missing languages stay on the English home", async () => {
  for (const header of ["en-US,en;q=0.9,es;q=0.8", "fr-FR,de;q=0.8", "*", "es;q=0", "constructor", ""]) {
    assert.equal(await destination("/", { "Accept-Language": header }), null, header);
  }
  assert.equal(await destination("/"), null);
});

test("choosing English from inside the site is respected", async () => {
  const es = { "Accept-Language": "es" };
  assert.equal(await destination("/", { ...es, Referer: `${ORIGIN}/es/` }), null);
  assert.equal(await destination("/", { ...es, "Sec-Fetch-Site": "same-origin" }), null);
  assert.equal(await destination("/", { ...es, Referer: "https://www.google.com/" }), `${ORIGIN}/es/`);
  assert.equal(await destination("/", { ...es, Referer: `${ORIGIN}.evil.com/` }), `${ORIGIN}/es/`);
});

test("only the base URL redirects, and it keeps the query string", async () => {
  const es = { "Accept-Language": "es" };
  for (const path of ["/es/", "/pt/", "/download/", "/docs/", "/api/store/stats"]) {
    assert.equal(await destination(path, es), null, path);
  }
  assert.equal(await destination("/", es, { method: "POST" }), null);
  assert.equal(await destination("/?utm_source=x", es), `${ORIGIN}/es/?utm_source=x`);
});

test("other hostnames still go to the canonical one first", async () => {
  const response = await visit("/", { "Accept-Language": "es" }, { origin: "https://www.libretracks.com" });
  assert.equal(response.status, 301);
  assert.equal(response.headers.get("Location"), `${ORIGIN}/`);
});
