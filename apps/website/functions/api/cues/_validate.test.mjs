import assert from "node:assert/strict";
import { test } from "node:test";
import { MAX_PACK_BYTES, validateMetadata, validatePack } from "./_validate.ts";

const blocked = ["porn", "casino"];
const item = (overrides = {}) => ({
  id: "i1",
  name: "Luces",
  body: { type: "midi", events: [] },
  ...overrides,
});
const pack = (overrides = {}) =>
  JSON.stringify({ format: "libretracks-cues", version: 1, id: "p", name: "n", items: [item()], rules: [], ...overrides });
const meta = (overrides = {}) => ({ name: "Luces", description: "", author: "Eri", license: "CC0", tags: ["luces"], lang: "es", ...overrides });

test("a valid pack passes and counts cues and rules", () => {
  const result = validatePack(pack(), blocked);
  assert.equal(result.ok, true);
  assert.equal(result.cueCount, 1);
});
test("too large, invalid JSON and wrong format are clear errors", () => {
  assert.equal(validatePack("x".repeat(MAX_PACK_BYTES + 1), blocked).code, "too_large");
  assert.equal(validatePack("{nope", blocked).code, "invalid_json");
  assert.equal(validatePack(JSON.stringify({ format: "other" }), blocked).code, "bad_format");
  assert.equal(validatePack(pack({ version: 99 }), blocked).code, "unknown_version");
});
test("actions outside the closed list are rejected", () => {
  const bad = item({ body: { type: "automation", actions: [{ type: "runCommand" }] } });
  assert.equal(validatePack(pack({ items: [bad] }), blocked).code, "forbidden_action");
  const plain = item({ body: { type: "automation", actions: [{ type: "plain", action: { type: "jump" } }] } });
  assert.equal(validatePack(pack({ items: [plain] }), blocked).code, "forbidden_action");
  const fine = item({ body: { type: "automation", actions: [{ type: "plain", action: { type: "setMetronome" } }] } });
  assert.equal(validatePack(pack({ items: [fine] }), blocked).ok, true);
});
test("paths, session ids, links and blocked words are rejected", () => {
  assert.equal(validatePack(pack({ items: [item({ path: "x" })] }), blocked).code, "forbidden_field");
  assert.equal(validatePack(pack({ items: [item({ name: "C:\\Users\\a\\x" })] }), blocked).code, "path_not_allowed");
  assert.equal(validatePack(pack({ items: [item({ name: "mira http://x.com" })] }), blocked).code, "link_not_allowed");
  assert.equal(validatePack(pack({ items: [item({ name: "CASINO" })] }), blocked).code, "blocked_word");
});
test("metadata: license required, limits, links and blocked words", () => {
  assert.equal(validateMetadata(meta(), blocked).license, "CC0");
  assert.equal(validateMetadata(meta({ license: "" }), blocked).code, "license_required");
  assert.equal(validateMetadata(meta({ license: "MIT" }), blocked).code, "license_required");
  assert.equal(validateMetadata(meta({ name: "x".repeat(61) }), blocked).code, "bad_metadata");
  assert.equal(validateMetadata(meta({ tags: Array(9).fill("a") }), blocked).code, "bad_metadata");
  assert.equal(validateMetadata(meta({ description: "visita www.spam.com" }), blocked).code, "link_not_allowed");
  assert.equal(validateMetadata(meta({ description: "Pórn" }), ["porn"]).code, "blocked_word");
});
