/// <reference types="@cloudflare/workers-types" />
import { actorHash, failure, isDayToken, json, LIMITS, preflight, reportThreshold, takeQuota, type CuesEnv } from "./_common";

/**
 * POST /api/cues/report  { token, packId }
 * One installation counts once per pack. At the threshold (5 by default) the
 * pack is `suspended` until the administrator restores or removes it.
 */
export const onRequestPost: PagesFunction<CuesEnv> = async ({ request, env }) => {
  let body: { token?: unknown; packId?: unknown };
  try {
    body = await request.json();
  } catch {
    return failure(400, "invalid_json", "The request is not valid JSON.");
  }
  if (!isDayToken(body.token)) return failure(400, "bad_token", "The installation token is missing or invalid.");
  const packId = typeof body.packId === "string" ? body.packId : "";
  const pack = await env.TELEMETRY_DB.prepare(`SELECT id FROM cue_packs WHERE id = ?1 AND status = 'published'`)
    .bind(packId)
    .first();
  if (!pack) return failure(404, "not_found", "That pack does not exist or was removed.");

  const actor = await actorHash(body.token);
  if (!(await takeQuota(env, actor, "report", LIMITS.reportsPerDay))) {
    return failure(429, "rate_limited", "You have reached today's report limit.");
  }
  await env.TELEMETRY_DB.prepare(
    `INSERT OR IGNORE INTO cue_reports (pack_id, reporter_hash, created_at) VALUES (?1, ?2, ?3)`,
  )
    .bind(packId, actor, Date.now())
    .run();
  const count = await env.TELEMETRY_DB.prepare(`SELECT COUNT(*) AS n FROM cue_reports WHERE pack_id = ?1`)
    .bind(packId)
    .first<{ n: number }>();
  const reports = count?.n ?? 0;
  const suspended = reports >= reportThreshold(env);
  await env.TELEMETRY_DB.prepare(
    `UPDATE cue_packs SET reports = ?1, status = CASE WHEN ?2 = 1 AND status = 'published' THEN 'suspended' ELSE status END WHERE id = ?3`,
  )
    .bind(reports, suspended ? 1 : 0, packId)
    .run();
  return json({ ok: true, suspended });
};

export const onRequestOptions: PagesFunction = async () => preflight();
