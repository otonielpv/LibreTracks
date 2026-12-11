/// <reference types="@cloudflare/workers-types" />
import { failure, json, preflight, type CuesEnv } from "../_common";

/** GET /api/cues/status/:id : the state of one pack, for its uploader ("my packs"). The id is unguessable. */
export const onRequestGet: PagesFunction<CuesEnv, "id"> = async ({ params, env }) => {
  const id = String(params.id ?? "");
  if (!/^[a-z0-9-]{8,40}$/.test(id)) return failure(404, "not_found", "That pack does not exist.");
  const row = await env.TELEMETRY_DB.prepare(`SELECT status FROM cue_packs WHERE id = ?1`).bind(id).first<{ status: string }>();
  if (!row) return failure(404, "not_found", "That pack does not exist.");
  return json({ status: row.status });
};

export const onRequestOptions: PagesFunction = async () => preflight();
