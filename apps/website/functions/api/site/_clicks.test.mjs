// Run: node --test functions/api/site/_clicks.test.mjs
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { before, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const here = import.meta.dirname;
const out = mkdtempSync(join(tmpdir(), "clicks-"));
const mods = {};
const ORIGIN = "https://libretracks.com";
const TOKEN = "admin-token-0123456789";

before(async () => {
  for (const [name, file] of [["click", "click.ts"], ["clicks", "clicks.ts"], ["lib", "../../../src/lib/clickTracking.ts"]]) {
    const outfile = join(out, `${name}.mjs`);
    await build({ entryPoints: [resolve(here, file)], bundle: true, format: "esm", platform: "neutral", outfile, logLevel: "silent" });
    mods[name] = await import(pathToFileURL(outfile).href);
  }
});

function makeEnv(migrated = true) {
  const db = new DatabaseSync(":memory:");
  if (migrated) db.exec(readFileSync(resolve(here, "../../../migrations/0011_site_clicks.sql"), "utf8"));
  const statement = (sql, params = []) => ({
    bind: (...next) => statement(sql, next),
    all: async () => ({ results: db.prepare(sql).all(...params) }),
    run: async () => void db.prepare(sql).run(...params),
    first: async () => db.prepare(sql).get(...params) ?? null,
  });
  return { db, env: { TELEMETRY_DB: { prepare: (sql) => statement(sql) }, ANALYTICS_ADMIN_TOKEN: TOKEN } };
}
const send = async (env, body, { origin = ORIGIN, host = ORIGIN } = {}) =>
  (await mods.click.onRequestPost({
    env,
    request: new Request(`${host}/api/site/click`, {
      method: "POST",
      headers: origin ? { Origin: origin } : {},
      body: typeof body === "string" ? body : JSON.stringify(body),
    }),
  })).status;
const read = (env, query = "", token = TOKEN) =>
  mods.clicks.onRequestGet({
    env,
    request: new Request(`${ORIGIN}/api/site/clicks${query}`, { headers: { Authorization: `Bearer ${token}` } }),
  });

test("repeated clicks add up in one row and credit the page that led to the download", async () => {
  const { db, env } = makeEnv();
  const guide = "/guides/backing-track-software/";
  assert.equal(await send(env, { path: guide, source: "", target: "download_page" }), 204);
  for (let i = 0; i < 3; i += 1) await send(env, { path: "/download/", source: guide, target: "windows" });
  await send(env, { path: "/download/", source: "", target: "google_play" });
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM site_clicks").get().n, 3);

  const { pages } = await (await read(env)).json();
  assert.deepEqual(pages, [
    { path: guide, downloadPage: 1, downloads: 3, targets: { windows: 3 } },
    { path: "/download/", downloadPage: 0, downloads: 1, targets: { google_play: 1 } },
  ]);
});

test("rejects other origins, unknown targets, odd paths and big bodies without writing", async () => {
  const { db, env } = makeEnv();
  const good = { path: "/", source: "", target: "windows" };
  assert.equal(await send(env, good, { origin: "https://evil.example" }), 403);
  assert.equal(await send(env, good, { origin: "" }), 403);
  assert.equal(await send(env, { ...good, target: "other" }), 400);
  assert.equal(await send(env, { ...good, path: "/a?email=x@y.z" }), 400);
  assert.equal(await send(env, { ...good, source: "https://google.com/" }), 400);
  assert.equal(await send(env, "null"), 400);
  assert.equal(await send(env, "{"), 400);
  assert.equal(await send(env, "x".repeat(600)), 413);
  const preview = "https://abc.libretracks.pages.dev";
  assert.equal(await send(env, good, { origin: preview, host: preview }), 204);
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM site_clicks").get().n, 0);
});

test("a full day stops new rows but keeps counting known ones", async () => {
  const { db, env } = makeEnv();
  await send(env, { path: "/", source: "", target: "windows" });
  const day = new Date().toISOString().slice(0, 10);
  const insert = db.prepare("INSERT INTO site_clicks VALUES (?, ?, '', 'linux', 1)");
  for (let i = 1; i < 3000; i += 1) insert.run(day, `/p${i}/`);
  await send(env, { path: "/new/", source: "", target: "windows" });
  await send(env, { path: "/", source: "", target: "windows" });
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM site_clicks").get().n, 3000);
  assert.equal(db.prepare("SELECT clicks FROM site_clicks WHERE path = '/'").get().clicks, 2);
});

test("reading needs the token, honours the range and names a missing migration", async () => {
  const { db, env } = makeEnv();
  db.exec("CREATE TABLE analytics_access_tokens (id, label, created_at, expires_at, last_used_at, use_count, token_hash)");
  assert.equal((await read(env, "", "wrong-token-0123456789")).status, 401);
  db.exec("INSERT INTO site_clicks VALUES ('2026-12-01', '/', '', 'macos', 4), ('2026-12-02', '/', '', 'macos', 9)");
  const range = `?from=${Date.parse("2026-12-01T00:00Z")}&to=${Date.parse("2026-12-02T00:00Z")}`;
  assert.equal((await (await read(env, range)).json()).pages[0].downloads, 4);
  const missing = await read(makeEnv(false).env);
  assert.equal(missing.status, 503);
  assert.equal((await missing.json()).error, "migration_required");
});

test("links are classified and the source is only an internal page", () => {
  const { clickTarget, clickSource } = mods.lib;
  const release = "https://github.com/otonielpv/LibreTracks/releases";
  const cases = {
    "/es/download/": "download_page",
    "/download": "download_page",
    "/download/stats/": null,
    "/guides/": null,
    "https://apps.apple.com/es/app/libretracks/id6811346212": "app_store",
    "https://play.google.com/store/apps/details?id=com.libretracks.app": "google_play",
    [`${release}/download/v1/LibreTracks_x64-setup.exe`]: "windows",
    [`${release}/download/v1/LibreTracks_universal.dmg`]: "macos",
    [`${release}/download/v1/LibreTracks.AppImage`]: "linux",
    [`${release}/tag/v1`]: "github",
    "https://github.com/otonielpv/LibreTracks": null,
    "mailto:a@b.c": null,
  };
  for (const [href, expected] of Object.entries(cases)) assert.equal(clickTarget(href, ORIGIN), expected, href);
  for (const target of Object.values(cases)) if (target) assert.ok(mods.click.CLICK_TARGETS.includes(target));

  assert.equal(clickSource("/pt/download/", `${ORIGIN}/pt/guias/`, ORIGIN), "/pt/guias/");
  assert.equal(clickSource("/download/", `${ORIGIN}/es/download/`, ORIGIN), "");
  assert.equal(clickSource("/download/", "https://www.google.com/", ORIGIN), "");
  assert.equal(clickSource("/guides/", `${ORIGIN}/`, ORIGIN), "");
});
