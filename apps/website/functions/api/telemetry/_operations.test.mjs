// Run: node --test functions/api/telemetry/_operations.test.mjs
import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { before, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const here = import.meta.dirname;
const migrations = resolve(here, "../../../migrations");
const out = mkdtempSync(join(tmpdir(), "operations-"));
const mods = {};
const TOKEN = "admin-token-0123456789";

before(async () => {
  for (const name of ["events", "operations", "operation-stats", "product-stats"]) {
    const outfile = join(out, `${name}.mjs`);
    await build({ entryPoints: [resolve(here, `${name}.ts`)], bundle: true, format: "esm", platform: "neutral", outfile, logLevel: "silent" });
    mods[name] = await import(pathToFileURL(outfile).href);
  }
});

/** A database with every migration applied in order, as in production. */
function makeEnv(upTo = "9999") {
  const db = new DatabaseSync(":memory:");
  for (const file of readdirSync(migrations).filter((name) => name.endsWith(".sql")).sort()) {
    if (file < upTo) db.exec(readFileSync(join(migrations, file), "utf8"));
  }
  const numbered = (sql, params) =>
    /\?\d/.test(sql) ? [Object.fromEntries(params.map((value, index) => [`?${index + 1}`, value]))] : params;
  const statement = (sql, params = []) => ({
    bind: (...next) => statement(sql, next),
    all: async () => ({ results: db.prepare(sql).all(...numbered(sql, params)) }),
    run: async () => void db.prepare(sql).run(...numbered(sql, params)),
    first: async () => db.prepare(sql).get(...numbered(sql, params)) ?? null,
  });
  return {
    db,
    env: {
      TELEMETRY_DB: {
        prepare: (sql) => statement(sql),
        batch: async (statements) => { for (const item of statements) await item.run(); },
      },
      ANALYTICS_ADMIN_TOKEN: TOKEN,
    },
  };
}

const device = (index = 0, os = "windows") => ({
  consentVersion: 4,
  version: "1.21.0",
  dailyDeviceToken: index.toString(16).padStart(64, "0"),
  os,
  arch: "x86_64",
  deviceClass: "desktop",
});
const row = (fields = {}) => ({
  operation: "audio_import", command: "", source: "command", outcome: "success", code: "",
  osCode: null, hint: "", site: "", traits: ["plain"], extension: "wav", count: 1, ...fields,
});
const failure = (fields = {}) =>
  row({ outcome: "error", code: "file_not_found", osCode: 2, command: "import_audio_files_from_paths",
    hint: "could not open * file", ...fields });

const request = (url, init) => new Request(`https://libretracks.com/api/telemetry/${url}`, init);
const post = (env, body, endpoint = "operations") =>
  mods[endpoint].onRequestPost({
    env,
    request: request(endpoint, { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body) }),
  });
// A range ends right now, exclusive: what was stored this very millisecond is
// not in it yet.
const settle = () => new Promise((done) => setTimeout(done, 5));
const stats = async (env, query = "", token = TOKEN) => {
  await settle();
  return mods["operation-stats"].onRequestGet({
    env, waitUntil: () => {},
    request: request(`operation-stats${query}`, { headers: { Authorization: `Bearer ${token}` } }),
  });
};

test("stores valid rows and drops, one by one, whatever is outside the vocabulary", async () => {
  const { db, env } = makeEnv();
  const response = await post(env, {
    ...device(),
    operations: [
      failure({ traits: ["spaces", "non_ascii"], count: 3 }),
      failure({ operation: "made_up" }),
      failure({ site: "pad_renderer.exe:12" }),
      failure({ hint: "could not open jose.wav" }),
      failure({ hint: "secreto" }),
      failure({ command: "C:\\Users\\José" }),
      failure({ site: "/Users/jose/song.wav:1" }),
      failure({ traits: ["C:\\Users\\José"] }),
      failure({ extension: "mi cancion" }),
      failure({ code: "" }),
      failure({ count: 0 }),
      null,
    ],
  });
  assert.equal(response.status, 202);
  assert.deepEqual(await response.json(), { accepted: 1 });
  const [stored] = db.prepare("SELECT * FROM telemetry_operation_events").all();
  assert.equal(stored.path_traits, "non_ascii,spaces");
  assert.equal(stored.count, 3);
  assert.equal(stored.os_code, 2);
  assert.equal(stored.country_code, "XX");
});

test("refuses other consent versions, bad devices, bad JSON and big bodies", async () => {
  const { db, env } = makeEnv();
  const good = { ...device(), operations: [row()] };
  for (const bad of [
    { ...good, consentVersion: 3 },
    { ...good, dailyDeviceToken: "x" },
    { ...good, os: "beos" },
    { ...good, operations: "none" },
    { ...good, operations: Array.from({ length: 31 }, () => row()) },
    null,
  ]) assert.equal((await post(env, bad)).status, 400);
  assert.equal((await post(env, "{")).status, 400);
  assert.equal((await post(env, "x".repeat(40_000))).status, 413);
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM telemetry_operation_events").get().n, 0);
});

test("caps the rows a device can store in a day", async () => {
  const { db, env } = makeEnv();
  for (let i = 0; i < 15; i += 1) {
    assert.equal((await post(env, { ...device(), operations: Array.from({ length: 30 }, () => row()) })).status, 202);
  }
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM telemetry_operation_events").get().n, 400);
});

test("accents that only hurt on Windows stand out against the successes", async () => {
  const { env } = makeEnv();
  // 20 devices import fine, 4 of them with accents; 5 fail, 4 with accents.
  for (let i = 0; i < 20; i += 1) {
    await post(env, { ...device(i), operations: [row({ traits: i < 4 ? ["non_ascii"] : ["plain"] })] });
  }
  for (let i = 0; i < 5; i += 1) {
    await post(env, { ...device(100 + i), operations: [failure({ traits: i < 4 ? ["non_ascii"] : ["plain"] })] });
  }
  await post(env, { ...device(200, "macos"), operations: [failure({ code: "no_room", osCode: null, count: 5 })] });
  await post(env, { ...device(201), operations: [row({ outcome: "cancelled" })] });

  const body = await (await stats(env)).json();
  const accents = body.errors.find((entry) => entry.code === "file_not_found");
  assert.equal(accents.category, "fixable");
  assert.deepEqual(accents.suspects, [{ trait: "non_ascii", failureShare: 80, successShare: 20 }]);
  assert.deepEqual(accents.systems, ["windows"]);
  assert.equal(accents.devices, 5);
  const user = body.errors.find((entry) => entry.code === "no_room");
  assert.equal(user.category, "user");
  assert.deepEqual(user.suspects, []);

  const [operation] = body.operations;
  assert.equal(operation.error, 10);
  assert.equal(operation.cancelled, 1);
  assert.deepEqual(operation.byCategory, { fixable: 5, user: 5, environment: 0, unclassified: 0 });
  // 20 of 25: the five user errors and the cancellation do not count.
  assert.equal(operation.reliability, 80);
});

test("cross-filters reach the errors, shared columns and cohorts alike", async () => {
  const { env } = makeEnv();
  await post(env, { ...device(1), operations: [failure()] });
  await post(env, { ...device(2, "macos"), operations: [failure()] });
  await post(env, { ...device(2, "macos"), event: "feature_video" }, "events");
  const devicesFor = async (query) => (await (await stats(env, query)).json()).errors[0]?.devices;
  assert.equal(await devicesFor(""), 2);
  assert.equal(await devicesFor("?f.os=macos"), 1);
  assert.equal(await devicesFor("?f.event=feature_video"), 1);
  assert.equal(await devicesFor("?f.os=linux"), undefined);
});

test("needs the dashboard token and says when the migration is missing", async () => {
  const { env } = makeEnv("0012");
  assert.equal((await stats(env, "", "wrong-token-0123456789")).status, 401);
  const response = await stats(env);
  assert.equal(response.status, 503);
  assert.deepEqual(await response.json(), { error: "migration_required" });
});

test("events accepts consent 3 and 4, and product-stats still reads them", async () => {
  const { db, env } = makeEnv();
  for (const consentVersion of [3, 4]) {
    const base = { ...device(consentVersion), consentVersion };
    const profile = { installationAgeBucket: "day_0", activeDaysBucket: "1" };
    assert.equal((await post(env, { ...base, event: "app_started", ...profile }, "events")).status, 202);
    assert.equal((await post(env, { ...base, event: "app_started" }, "events")).status, 400);
    assert.equal((await post(env, { ...base, event: "project_opened" }, "events")).status, 202);
  }
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM telemetry_product_events").get().n, 2);
  await settle();
  const response = await mods["product-stats"].onRequestGet({
    env, waitUntil: () => {},
    request: request("product-stats?days=7", { headers: { Authorization: `Bearer ${TOKEN}` } }),
  });
  const body = await response.json();
  assert.equal(body.activeDeviceDays, 2);
  assert.equal(body.quality.find((entry) => entry.key === "project_open").successes, 2);
});
