/// <reference types="@cloudflare/workers-types" />

import {
  CORS_HEADERS,
  type DeviceFields,
  edgeCountry,
  isValidDevice,
  response,
} from "./_ingest";
import { parseOperationRow } from "./_operations";

/**
 * Ingestion of operation outcomes: `{ ...device, consentVersion, operations }`.
 * Reading them back is `operation-stats`, behind the dashboard token.
 */

interface Env {
  TELEMETRY_DB: D1Database;
}

const MAX_BODY_BYTES = 32 * 1024;
const MAX_ROWS = 30;
// A device sends equal results already added up, so a normal day is a few
// dozen rows. The cap bounds a broken or hostile client without keeping an IP.
const MAX_ROWS_PER_TOKEN_AND_DAY = 400;
const RETENTION_MS = 90 * 86_400_000;

export const onRequestOptions: PagesFunction<Env> = async () =>
  new Response(null, { status: 204, headers: CORS_HEADERS });

export const onRequestPost: PagesFunction<Env> = async ({ request, env }) => {
  if (Number(request.headers.get("content-length") ?? "0") > MAX_BODY_BYTES) {
    return response(413, { error: "payload_too_large" });
  }
  let payload: Record<string, unknown>;
  try {
    const body = await request.text();
    if (body.length > MAX_BODY_BYTES) return response(413, { error: "payload_too_large" });
    payload = JSON.parse(body) as Record<string, unknown>;
  } catch {
    return response(400, { error: "invalid_json" });
  }
  if (
    !payload ||
    typeof payload !== "object" ||
    // Consent to this dataset starts at version 4.
    payload.consentVersion !== 4 ||
    !isValidDevice(payload) ||
    !Array.isArray(payload.operations) ||
    payload.operations.length > MAX_ROWS
  ) {
    return response(400, { error: "invalid_payload" });
  }
  // A row this version of the site does not understand is dropped on its own:
  // rejecting the batch would make the app resend it forever.
  const rows = payload.operations.map(parseOperationRow).filter((row) => row !== null);
  if (rows.length === 0) return response(202, { accepted: 0 });

  const device = payload as unknown as DeviceFields;
  const now = Date.now();
  const recent = await env.TELEMETRY_DB.prepare(
    `SELECT COUNT(*) AS count FROM telemetry_operation_events
      WHERE daily_device_token = ?1 AND received_at >= ?2`,
  )
    .bind(device.dailyDeviceToken, now - 86_400_000)
    .first<{ count: number }>();
  const room = MAX_ROWS_PER_TOKEN_AND_DAY - (recent?.count ?? 0);
  if (room <= 0) return response(202, { accepted: 0 });
  const accepted = rows.slice(0, room);

  await env.TELEMETRY_DB.batch([
    // One statement for the whole batch: D1 limits statements per request and
    // bound parameters per statement.
    env.TELEMETRY_DB.prepare(
      `INSERT INTO telemetry_operation_events
        (received_at, utc_day, daily_device_token, app_version, os, arch,
         device_class, country_code, operation, outcome, source, command, code,
         os_code, hint, site, path_traits, extension, count)
       SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
              json_extract(value, '$.operation'), json_extract(value, '$.outcome'),
              json_extract(value, '$.source'), json_extract(value, '$.command'),
              json_extract(value, '$.code'), json_extract(value, '$.osCode'),
              json_extract(value, '$.hint'), json_extract(value, '$.site'),
              json_extract(value, '$.traits'), json_extract(value, '$.extension'),
              json_extract(value, '$.count')
         FROM json_each(?9)`,
    ).bind(
      now,
      new Date(now).toISOString().slice(0, 10),
      device.dailyDeviceToken,
      device.version,
      device.os,
      device.arch,
      device.deviceClass,
      edgeCountry(request),
      JSON.stringify(accepted.map((row) => ({ ...row, traits: row.traits.join(",") }))),
    ),
    env.TELEMETRY_DB.prepare(
      "DELETE FROM telemetry_operation_events WHERE received_at < ?1",
    ).bind(now - RETENTION_MS),
  ]);

  return response(202, { accepted: accepted.length });
};
