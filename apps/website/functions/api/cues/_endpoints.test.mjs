// Endpoint tests with a D1 shim over node:sqlite and an in-memory R2.
// Run: node --test functions/api/cues/
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { before, test } from "node:test";
import { pathToFileURL } from "node:url";
import { build } from "esbuild";

const here = import.meta.dirname;
const out = mkdtempSync(join(tmpdir(), "cues-"));
const mods = {};

before(async () => {
  for (const [name, file] of [["upload", "upload.ts"], ["list", "list.ts"], ["report", "report.ts"], ["admin", "admin.ts"], ["pack", "pack/[id].ts"]]) {
    const outfile = join(out, `${name}.mjs`);
    await build({ entryPoints: [resolve(here, file)], bundle: true, format: "esm", platform: "neutral", outfile, logLevel: "silent" });
    mods[name] = await import(pathToFileURL(outfile).href);
  }
});

function makeEnv(extra = {}) {
  const db = new DatabaseSync(":memory:");
  const migrations = resolve(here, "../../../migrations");
  db.exec(readFileSync(join(migrations, readdirSync(migrations).find((f) => f.startsWith("0010"))), "utf8"));
  const statement = (sql, params = []) => ({
    bind: (...next) => statement(sql, next),
    first: async () => db.prepare(sql).get(...params) ?? null,
    all: async () => ({ results: db.prepare(sql).all(...params) }),
    run: async () => { db.prepare(sql).run(...params); return { success: true }; },
  });
  const files = new Map();
  return {
    TELEMETRY_DB: { prepare: (sql) => statement(sql), batch: async (list) => { for (const s of list) await s.run(); } },
    CUES_BUCKET: {
      put: async (key, value) => void files.set(key, value),
      get: async (key) => (files.has(key) ? { body: files.get(key) } : null),
      delete: async (key) => void files.delete(key),
    },
    CUES_ADMIN_TOKEN: "admin-token-0123456789",
    ...extra,
  };
}

const token = (n) => String(n).padStart(64, "0").replace(/0/g, "a").slice(0, 63) + (n % 10);
const packText = JSON.stringify({ format: "libretracks-cues", version: 1, id: "p", name: "n", items: [{ id: "i", name: "Luces", body: { type: "midi", events: [] } }], rules: [] });
const meta = { name: "Luces", description: "Para directo", author: "Eri", license: "CC0", tags: ["luces"], lang: "es" };
const post = (mod, env, body, headers = {}) =>
  mod.onRequestPost({ request: new Request("https://x/api", { method: "POST", body: JSON.stringify(body), headers }), env, params: {} });
const get = (mod, env, path = "https://x/api", params = {}, headers = {}) =>
  mod.onRequestGet({ request: new Request(path, { headers }), env, params });
const upload = (env, tok, over = {}) => post(mods.upload, env, { token: tok, metadata: meta, pack: packText, ...over });

test("C1 + C2: a pack without license is rejected, a valid one shows in list and downloads", async () => {
  const env = makeEnv();
  const bad = await upload(env, token(1), { metadata: { ...meta, license: "" } });
  assert.equal(bad.status, 422);
  assert.equal((await bad.json()).error, "license_required");
  const big = await upload(env, token(1), { pack: "x".repeat(300 * 1024) });
  assert.equal((await big.json()).error, "too_large");

  const ok = await upload(env, token(1));
  assert.equal(ok.status, 201);
  const { id } = await ok.json();
  const list = await (await get(mods.list, env)).json();
  assert.equal(list.packs.length, 1);
  assert.deepEqual(list.packs[0].tags, ["luces"]);
  const file = await get(mods.pack, env, "https://x", { id });
  assert.equal(file.status, 200);
  assert.equal(await file.text(), packText);
  assert.equal((await (await get(mods.list, env, "https://x/api?q=zzz")).json()).packs.length, 0);
});

test("C2 prequeue: held until approved", async () => {
  const env = makeEnv();
  await post(mods.admin, env, { action: "prequeue", value: "on" }, { Authorization: `Bearer ${env.CUES_ADMIN_TOKEN}` });
  const { id, status } = await (await upload(env, token(2))).json();
  assert.equal(status, "pending");
  assert.equal((await (await get(mods.list, env)).json()).packs.length, 0);
  await post(mods.admin, env, { action: "approve", id }, { Authorization: `Bearer ${env.CUES_ADMIN_TOKEN}` });
  assert.equal((await (await get(mods.list, env)).json()).packs.length, 1);
});

test("C2b: link and blocked word rejected with the reason", async () => {
  const env = makeEnv();
  const link = await upload(env, token(3), { metadata: { ...meta, description: "mira www.spam.com" } });
  assert.equal((await link.json()).error, "link_not_allowed");
  const word = await upload(env, token(3), { metadata: { ...meta, name: "Casino gratis" } });
  assert.equal((await word.json()).error, "blocked_word");
});

test("C2c + C4: 5 distinct installs suspend; the same one counts once; remove hides it", async () => {
  const env = makeEnv();
  const { id } = await (await upload(env, token(4))).json();
  for (let i = 0; i < 3; i += 1) await post(mods.report, env, { token: token(10), packId: id });
  let res = await (await post(mods.report, env, { token: token(11), packId: id })).json();
  assert.equal(res.suspended, false);
  for (const n of [12, 13]) res = await (await post(mods.report, env, { token: token(n), packId: id })).json();
  assert.equal(res.suspended, false);
  res = await (await post(mods.report, env, { token: token(14), packId: id })).json();
  assert.equal(res.suspended, true);
  assert.equal((await (await get(mods.list, env)).json()).packs.length, 0);
  assert.equal((await get(mods.pack, env, "https://x", { id })).status, 404);

  const auth = { Authorization: `Bearer ${env.CUES_ADMIN_TOKEN}` };
  assert.equal((await (await get(mods.admin, env, "https://x/api?status=suspended", {}, auth)).json()).packs.length, 1);
  await post(mods.admin, env, { action: "restore", id }, auth);
  assert.equal((await (await get(mods.list, env)).json()).packs.length, 1);
  await post(mods.admin, env, { action: "remove", id }, auth);
  assert.equal((await (await get(mods.list, env)).json()).packs.length, 0);
  assert.equal((await get(mods.pack, env, "https://x", { id })).status, 404);
});

test("C3: the daily upload limit answers 429 rate_limited; admin needs the token", async () => {
  const env = makeEnv();
  for (let i = 0; i < 3; i += 1) assert.equal((await upload(env, token(5))).status, 201);
  const over = await upload(env, token(5));
  assert.equal(over.status, 429);
  assert.equal((await over.json()).error, "rate_limited");
  assert.equal((await get(mods.admin, env)).status, 401);
});
