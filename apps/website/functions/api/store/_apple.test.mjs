import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";
import {
  APPLE_BATCH,
  APPLE_COUNTRIES,
  fetchAppleRatings,
  fetchAppleReviews,
  guessLanguage,
  mergeAppleReviews,
  readAppleRatings,
} from "./_apple.ts";

// Read, not imported: Cloudflare's build also parses this file, with an esbuild
// that does not know `import ... with { type: "json" }` and fails the deploy.
const seed = JSON.parse(readFileSync(join(import.meta.dirname, "../../../src/data/storeReviews.json"), "utf8"));

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** `answer(country, attempt)` returns a rating count, or a Response to send as is. */
function mockLookup(answer) {
  const attempts = {};
  globalThis.fetch = async (url) => {
    const country = new URL(url).searchParams.get("cc");
    attempts[country] = (attempts[country] ?? 0) + 1;
    const result = answer(country, attempts[country]);
    if (result instanceof Response) return result;
    return Response.json({ results: { 6811346212: { userRating: { ratingCount: result, value: result ? 5 : 0 } } } });
  };
  return attempts;
}

const denied = () => new Response("", { status: 403 });

/** Runs batches until the round is over; fails if it never ends. */
async function fullRound(refresh, state) {
  for (let batch = 0; batch < 10; batch += 1) {
    state = await refresh(state);
    if (!state.pending) return state;
  }
  assert.fail("the round never ends");
}

test("a round adds new countries and updates the known ones, a batch at a time", async () => {
  const attempts = mockLookup((country) => ({ us: 5, py: 1 })[country] ?? 0);
  const first = await fetchAppleRatings({ us: { count: 1, average: 5 } });
  assert.equal(Object.keys(attempts).length, APPLE_BATCH);
  assert.equal(first.pending, true);
  const { countries, failed } = await fullRound(fetchAppleRatings, first);
  assert.deepEqual(countries, { us: { count: 5, average: 5 }, py: { count: 1, average: 5 } });
  assert.deepEqual(failed, {});
  assert.deepEqual(attempts, Object.fromEntries(APPLE_COUNTRIES.map((country) => [country, 1])));
});

test("a refused country keeps its value, is reported and does not block the rest", async () => {
  mockLookup((country) => (country === "us" ? denied() : country === "py" ? 1 : 0));
  let state = { us: { count: 1, average: 5 } };
  for (let batch = 0; batch < 8; batch += 1) state = await fetchAppleRatings(state);
  assert.deepEqual(state.countries, { us: { count: 1, average: 5 }, py: { count: 1, average: 5 } });
  assert.deepEqual(state.failed, { us: "HTTP 403" });
  mockLookup((country) => (country === "us" ? 5 : 0));
  state = await fetchAppleRatings(state);
  assert.equal(state.countries.us.count, 5);
  assert.deepEqual(state.failed, {});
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
  for (const key of ["appleReviews", "appleDownloads", "github", "playReviews", "playBucket"]) put.run(key, "{}", Date.now());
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
  for (let batch = 0; batch < 5; batch += 1) {
    await request();
    if (nextTryIn() < HOUR) db.exec("UPDATE store_cache SET fetched_at = fetched_at - 120000 WHERE key = 'appleRatings'");
  }
  assert.deepEqual(await request(), { count: 6, average: 5, countries: 2 });
  assert.ok(nextTryIn() > 5 * HOUR, "answered: waits the whole TTL");
});

const entry = (id, reviewerName, contents, rating = 5) => ({
  review: { id, reviewerName, contents, rating, title: "Genial", date: "2026-12-20T10:25:15.000Z" },
});

function mockPages(answer) {
  globalThis.fetch = async (url) => {
    const result = answer(new URL(url).pathname.split("/")[1]);
    if (result instanceof Response) return result;
    const shelfMapping = result ? { allProductReviews: { items: result } } : {};
    const json = JSON.stringify({ data: [{ data: { shelfMapping } }] });
    return new Response(`<html><script type="application/json" id="serialized-server-data">${json}</script></html>`);
  };
}

test("reviews: reads one or several per country and keeps the ones the page drops", async () => {
  mockPages((country) =>
    country === "mx" ? [entry("1", "Ana", "Muy buena para tocar")] : country === "co" ? [entry("2", "Leo", "x"), entry("3", "Eva", "y")] : null,
  );
  const first = await fullRound(fetchAppleReviews, null);
  assert.deepEqual(first.items.map((review) => review.id).sort(), ["appstore-1", "appstore-2", "appstore-3"]);
  assert.deepEqual(first.items.find((review) => review.id === "appstore-1"), {
    id: "appstore-1", store: "appstore", country: "MX", author: "Ana", rating: 5, date: "2026-12-20",
    language: "es", title: "Genial", text: "Muy buena para tocar",
  });
  mockPages((country) => (country === "co" ? denied() : country === "mx" ? [entry("1", "Ana", "Editada", 4)] : null));
  let second = { ...first, checked: {} };
  for (let batch = 0; batch < 5; batch += 1) second = await fetchAppleReviews(second);
  assert.equal(second.items.length, 3);
  assert.equal(second.items.find((review) => review.id === "appstore-1").text, "Editada");
  assert.deepEqual(second.failed, { co: "HTTP 403" });
});

test("reviews: a seeded review is not repeated when the page carries it", () => {
  const live = [{ country: "CO", author: "Ronpmusic", text: "live" }];
  const merged = mergeAppleReviews(live, [{ country: "CO", author: "ronpmusic", text: "seed" }, { country: "GT", author: "R", text: "only seed" }]);
  assert.deepEqual(merged.map((review) => review.text), ["live", "only seed"]);
});

test("reviews: the language is guessed like the seeded ones say", () => {
  for (const review of seed.reviews.filter((item) => item.store === "appstore")) {
    assert.equal(guessLanguage(`${review.title} ${review.text}`, review.country.toLowerCase()), review.language, review.author);
  }
  assert.equal(guessLanguage("Muito bom, melhor aplicativo para tocar", "us"), "pt");
});

test("an answer in another shape is a failure, not a zero", async () => {
  globalThis.fetch = async () => new Response("{}");
  const { countries, failed } = await fetchAppleRatings({ us: { count: 5, average: 5 } });
  assert.deepEqual(countries, { us: { count: 5, average: 5 } });
  assert.equal(failed.us, "no rating count");
  assert.equal((await fetchAppleReviews(null)).failed.us, "unexpected page");
});
