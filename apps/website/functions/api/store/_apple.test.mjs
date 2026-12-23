import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";
import { APPLE_COUNTRIES, fetchAppleRatings, readAppleRatings } from "./_apple.ts";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** `answer(country, attempt)` returns a rating count, or a Response to send as is. */
function mockLookup(answer) {
  const attempts = {};
  globalThis.fetch = async (url) => {
    const country = new URL(url).searchParams.get("country");
    attempts[country] = (attempts[country] ?? 0) + 1;
    const result = answer(country, attempts[country]);
    if (result instanceof Response) return result;
    return Response.json({ results: [{ userRatingCount: result, averageUserRating: result ? 5 : 0 }] });
  };
  return attempts;
}

const denied = () => new Response("", { status: 403 });

test("adds new countries and updates the known ones", async () => {
  mockLookup((country) => ({ us: 5, py: 1 })[country] ?? 0);
  const { countries, failed } = await fetchAppleRatings({ us: { count: 1, average: 5 } });
  assert.deepEqual(countries, { us: { count: 5, average: 5 }, py: { count: 1, average: 5 } });
  assert.deepEqual(failed, {});
});

test("retries a country that was refused once", async () => {
  mockLookup((country, attempt) => (country === "us" ? (attempt === 1 ? denied() : 5) : 0));
  const { countries, failed } = await fetchAppleRatings({});
  assert.equal(countries.us.count, 5);
  assert.deepEqual(failed, {});
});

test("a refusal keeps the previous value and is reported", async () => {
  const attempts = mockLookup(denied);
  const { countries, failed } = await fetchAppleRatings({ us: { count: 1, average: 5 } });
  assert.deepEqual(countries, { us: { count: 1, average: 5 } });
  assert.equal(Object.keys(failed).length, APPLE_COUNTRIES.length);
  assert.equal(failed.us, "HTTP 403");
  assert.ok(Object.values(attempts).reduce((a, b) => a + b) < 45, "stays under the subrequest limit");
});

test("reads both the old and the new cache shape", () => {
  const countries = { us: { count: 1, average: 5 } };
  assert.deepEqual(readAppleRatings(countries), countries);
  assert.deepEqual(readAppleRatings({ countries, failed: {} }), countries);
  assert.deepEqual(readAppleRatings(null), {});
});

test("the endpoint heals an old cache row and retries a refused refresh soon", async () => {
  const here = import.meta.dirname;
  const outfile = join(mkdtempSync(join(tmpdir(), "store-")), "stats.mjs");
  await build({ entryPoints: [join(here, "stats.ts")], bundle: true, format: "esm", platform: "neutral", outfile, logLevel: "silent" });
  const { onRequestGet } = await import(pathToFileURL(outfile).href);

  const HOUR = 3_600_000;
  const db = new DatabaseSync(":memory:");
  db.exec(readFileSync(join(here, "../../../migrations/0009_store_stats.sql"), "utf8"));
  const put = db.prepare("INSERT OR REPLACE INTO store_cache (key, json, fetched_at) VALUES (?, ?, ?)");
  for (const key of ["appleDownloads", "github", "playReviews", "playBucket"]) put.run(key, "{}", Date.now());
  const statement = (sql, params = []) => ({
    bind: (...next) => statement(sql, next),
    first: async () => db.prepare(sql).get(...params) ?? null,
    all: async () => ({ results: db.prepare(sql).all(...params) }),
    run: async () => db.prepare(sql).run(...params),
  });
  const request = async () => {
    const background = [];
    const env = { TELEMETRY_DB: { prepare: (sql) => statement(sql) } };
    const response = await onRequestGet({ env, waitUntil: (promise) => background.push(promise) });
    await Promise.all(background);
    return (await response.json()).ratings.appstore;
  };
  const nextTryIn = () =>
    db.prepare("SELECT fetched_at FROM store_cache WHERE key = 'appleRatings'").get().fetched_at + 6 * HOUR - Date.now();

  // The row as production had it: the bare country map, already stale.
  put.run("appleRatings", JSON.stringify({ us: { count: 1, average: 5 } }), Date.now() - 7 * HOUR);
  mockLookup(denied);
  assert.equal((await request()).count, 1);
  assert.equal((await request()).count, 1);
  assert.ok(nextTryIn() < 0.5 * HOUR, "refused: tries again in minutes");

  db.exec(`UPDATE store_cache SET fetched_at = ${Date.now() - 7 * HOUR} WHERE key = 'appleRatings'`);
  mockLookup((country) => ({ us: 5, py: 1 })[country] ?? 0);
  await request();
  assert.deepEqual(await request(), { count: 6, average: 5, countries: 2 });
  assert.ok(nextTryIn() > 5 * HOUR, "answered: waits the whole TTL");
});
