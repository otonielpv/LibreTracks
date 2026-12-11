/// <reference types="@cloudflare/workers-types" />
import { validateMetadata, validatePack } from "./_validate";
import { actorHash, blocked, failure, isDayToken, json, LIMITS, preflight, prequeueOn, takeQuota, type CuesEnv } from "./_common";

/**
 * POST /api/cues/upload  { token, metadata: {name, description, author, license, tags, lang}, pack: "<.ltcues text>" }
 * Publishes at once when it passes the filters (D9c); `pending` if the
 * moderation switch `prequeue` is on.
 */
export const onRequestPost: PagesFunction<CuesEnv> = async ({ request, env }) => {
  let body: { token?: unknown; metadata?: unknown; pack?: unknown };
  try {
    body = await request.json();
  } catch {
    return failure(400, "invalid_json", "The request is not valid JSON.");
  }
  if (!isDayToken(body.token)) return failure(400, "bad_token", "The installation token is missing or invalid.");
  if (typeof body.pack !== "string") return failure(400, "bad_format", "The pack is missing.");

  const meta = validateMetadata(body.metadata, blocked);
  if ("ok" in meta) return failure(422, meta.code, meta.message);
  const checked = validatePack(body.pack, blocked);
  if (!checked.ok) return failure(422, checked.code, checked.message);

  const actor = await actorHash(body.token);
  if (!(await takeQuota(env, actor, "upload", LIMITS.uploadsPerDay))) {
    return failure(429, "rate_limited", "You have reached today's upload limit. Try again tomorrow.");
  }

  const id = crypto.randomUUID();
  const r2Key = `packs/${id}.ltcues`;
  await env.CUES_BUCKET.put(r2Key, body.pack, { httpMetadata: { contentType: "application/json" } });
  const status = (await prequeueOn(env)) ? "pending" : "published";
  const version = Number((checked.pack as { version: number }).version);
  await env.TELEMETRY_DB.prepare(
    `INSERT INTO cue_packs (id, name, description, author, license, tags, lang, format_version, cue_count, rule_count,
                            bytes, r2_key, status, created_at, uploader_hash)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)`,
  )
    .bind(id, meta.name, meta.description, meta.author, meta.license, JSON.stringify(meta.tags), meta.lang, version,
      checked.cueCount, checked.ruleCount, checked.bytes, r2Key, status, Date.now(), actor)
    .run();
  return json({ id, status }, 201);
};

export const onRequestOptions: PagesFunction = async () => preflight();
