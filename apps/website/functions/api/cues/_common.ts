/// <reference types="@cloudflare/workers-types" />
import blockedWords from "./blocked-words.json";
import { bearerToken, constantTimeEquals, MIN_ADMIN_TOKEN_LENGTH, sha256Hex } from "../telemetry/_auth";

export interface CuesEnv {
  TELEMETRY_DB: D1Database;
  CUES_BUCKET: R2Bucket;
  /** Admin secret of the moderation endpoint. */
  CUES_ADMIN_TOKEN?: string;
  /** Reports from distinct installations that suspend a pack. Default 5. */
  CUES_REPORT_THRESHOLD?: string;
}

export const LIMITS = { uploadsPerDay: 3, reportsPerDay: 20, pageSize: 30 };
export const blocked: string[] = blockedWords.words;

export const CORS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
  "Access-Control-Allow-Headers": "Content-Type, Authorization",
  "Access-Control-Max-Age": "86400",
};

export function json(body: unknown, status = 200, extra: Record<string, string> = {}): Response {
  return Response.json(body, { status, headers: { ...CORS, "Cache-Control": "no-store", ...extra } });
}

/** Errors the app can translate: a stable `error` code plus a readable `message`. */
export const failure = (status: number, error: string, message: string, extra: object = {}) =>
  json({ error, message, ...extra }, status);

export function preflight(): Response {
  return new Response(null, { status: 204, headers: CORS });
}

export function isDayToken(value: unknown): value is string {
  return typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
}

export const today = () => new Date().toISOString().slice(0, 10);

/** The anonymous installation hash: the daily token is never stored as sent. */
export async function actorHash(token: string): Promise<string> {
  return sha256Hex(`cues:${token}`);
}

/**
 * Counts one use of `kind` today and says whether it is still within `max`.
 * The counter is incremented first so two parallel requests cannot both slip
 * under the limit.
 */
export async function takeQuota(env: CuesEnv, actor: string, kind: string, max: number): Promise<boolean> {
  const row = await env.TELEMETRY_DB.prepare(
    `INSERT INTO cue_limits (day, actor_hash, kind, count) VALUES (?1, ?2, ?3, 1)
       ON CONFLICT (day, actor_hash, kind) DO UPDATE SET count = count + 1
     RETURNING count`,
  )
    .bind(today(), actor, kind)
    .first<{ count: number }>();
  return (row?.count ?? 1) <= max;
}

export function reportThreshold(env: CuesEnv): number {
  const value = Number(env.CUES_REPORT_THRESHOLD);
  return Number.isInteger(value) && value > 0 ? value : 5;
}

export function isAdmin(request: Request, env: CuesEnv): boolean {
  const expected = env.CUES_ADMIN_TOKEN;
  if (!expected || expected.length < MIN_ADMIN_TOKEN_LENGTH) return false;
  const supplied = bearerToken(request);
  return supplied.length >= MIN_ADMIN_TOKEN_LENGTH && constantTimeEquals(supplied, expected);
}

export async function prequeueOn(env: CuesEnv): Promise<boolean> {
  const row = await env.TELEMETRY_DB.prepare(`SELECT value FROM cue_settings WHERE key = 'prequeue'`).first<{ value: string }>();
  return row?.value === "on";
}
