/// <reference types="@cloudflare/workers-types" />
import { CORS, failure, preflight, type CuesEnv } from "../_common";

/** GET /api/cues/pack/:id : the .ltcues as stored. Only published packs. */
export const onRequestGet: PagesFunction<CuesEnv, "id"> = async ({ params, env }) => {
  const id = String(params.id ?? "");
  if (!/^[a-z0-9-]{8,40}$/.test(id)) return failure(404, "not_found", "That pack does not exist.");
  const row = await env.TELEMETRY_DB.prepare(`SELECT r2_key FROM cue_packs WHERE id = ?1 AND status = 'published'`)
    .bind(id)
    .first<{ r2_key: string }>();
  if (!row) return failure(404, "not_found", "That pack does not exist or was removed.");
  const object = await env.CUES_BUCKET.get(row.r2_key);
  if (!object) return failure(404, "not_found", "That pack does not exist or was removed.");
  return new Response(object.body, {
    headers: { ...CORS, "Content-Type": "application/json", "Cache-Control": "public, max-age=300" },
  });
};

export const onRequestOptions: PagesFunction = async () => preflight();
