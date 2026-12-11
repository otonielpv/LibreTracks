/// <reference types="@cloudflare/workers-types" />
import { failure, isAdmin, json, preflight, type CuesEnv } from "./_common";

/**
 * Moderation, with the CUES_ADMIN_TOKEN secret as a bearer token.
 *   GET  /api/cues/admin?status=suspended|reported|pending|published|removed
 *   POST /api/cues/admin { action: "restore"|"remove"|"approve", id }
 *   POST /api/cues/admin { action: "prequeue", value: "on"|"off" }
 * Driven by scripts/cues-moderation.mjs.
 */
export const onRequestGet: PagesFunction<CuesEnv> = async ({ request, env }) => {
  if (!isAdmin(request, env)) return failure(401, "unauthorized", "Unauthorized.");
  const status = new URL(request.url).searchParams.get("status") ?? "suspended";
  const where = status === "reported" ? "reports > 0 AND status = 'published'" : "status = ?1";
  const query = `SELECT id, name, author, license, status, reports, cue_count, created_at FROM cue_packs WHERE ${where} ORDER BY created_at DESC LIMIT 200`;
  const statement = env.TELEMETRY_DB.prepare(query);
  const result = await (status === "reported" ? statement : statement.bind(status)).all();
  const setting = await env.TELEMETRY_DB.prepare(`SELECT value FROM cue_settings WHERE key = 'prequeue'`).first<{ value: string }>();
  return json({ packs: result.results, prequeue: setting?.value === "on" });
};

export const onRequestPost: PagesFunction<CuesEnv> = async ({ request, env }) => {
  if (!isAdmin(request, env)) return failure(401, "unauthorized", "Unauthorized.");
  const body = (await request.json().catch(() => ({}))) as { action?: string; id?: string; value?: string };
  const db = env.TELEMETRY_DB;
  if (body.action === "prequeue") {
    const value = body.value === "on" ? "on" : "off";
    await db.prepare(`INSERT INTO cue_settings (key, value) VALUES ('prequeue', ?1) ON CONFLICT (key) DO UPDATE SET value = ?1`).bind(value).run();
    return json({ prequeue: value === "on" });
  }
  const id = String(body.id ?? "");
  const pack = await db.prepare(`SELECT status FROM cue_packs WHERE id = ?1`).bind(id).first<{ status: string }>();
  if (!pack) return failure(404, "not_found", "That pack does not exist.");
  if (body.action === "restore") {
    await db.batch([
      db.prepare(`UPDATE cue_packs SET status = 'published', reports = 0 WHERE id = ?1`).bind(id),
      db.prepare(`DELETE FROM cue_reports WHERE pack_id = ?1`).bind(id),
    ]);
    return json({ id, status: "published" });
  }
  if (body.action === "approve") {
    await db.prepare(`UPDATE cue_packs SET status = 'published' WHERE id = ?1 AND status = 'pending'`).bind(id).run();
    return json({ id, status: "published" });
  }
  if (body.action === "remove") {
    await db.prepare(`UPDATE cue_packs SET status = 'removed' WHERE id = ?1`).bind(id).run();
    // The file stays in R2 so a removal can be undone with `restore`; it is not served.
    return json({ id, status: "removed" });
  }
  return failure(400, "bad_action", "Unknown action.");
};

export const onRequestOptions: PagesFunction = async () => preflight();
