/// <reference types="@cloudflare/workers-types" />

/**
 * Counts a click on a download or store link of the website.
 *
 * Only adds one to a daily total. Nothing about the visitor is read or stored,
 * which is why the site needs no cookie banner for it.
 */

interface Env {
  TELEMETRY_DB: D1Database;
}

// Mirrors ClickTarget in src/lib/clickTracking.ts.
export const CLICK_TARGETS = [
  "download_page",
  "windows",
  "macos",
  "linux",
  "github",
  "app_store",
  "google_play",
] as const;

const TARGETS = new Set<string>(CLICK_TARGETS);
const PATH = /^\/(?:[a-z0-9-]+\/)*$/;
const MAX_PATH = 120;
const MAX_BODY = 512;
// The path comes from the browser, so a script could invent new ones all day.
// Real traffic uses a few hundred combinations; past this only known rows grow.
const MAX_ROWS_PER_DAY = 3000;

const isPath = (value: unknown): value is string =>
  typeof value === "string" && value.length <= MAX_PATH && PATH.test(value);

const reply = (status: number) => new Response(null, { status, headers: { "Cache-Control": "no-store" } });

export const onRequestPost: PagesFunction<Env> = async ({ request, env }) => {
  const host = new URL(request.url).host;
  let origin = "";
  try {
    origin = new URL(request.headers.get("Origin") ?? "").host;
  } catch {
    // Missing or malformed: rejected right below.
  }
  if (origin !== host) return reply(403);
  // Preview deployments share the production database.
  if (host.endsWith(".pages.dev")) return reply(204);

  const body = await request.text();
  if (body.length > MAX_BODY) return reply(413);
  let click: { path?: unknown; source?: unknown; target?: unknown } | null;
  try {
    click = JSON.parse(body);
  } catch {
    return reply(400);
  }
  const { path, source = "", target } = click ?? {};
  if (!isPath(path) || !(source === "" || isPath(source)) || typeof target !== "string" || !TARGETS.has(target)) {
    return reply(400);
  }

  try {
    await env.TELEMETRY_DB.prepare(
      `INSERT INTO site_clicks (day, path, source, target, clicks)
       SELECT ?1, ?2, ?3, ?4, 1
        WHERE (SELECT COUNT(*) FROM site_clicks WHERE day = ?1) < ?5
           OR EXISTS (SELECT 1 FROM site_clicks
                       WHERE day = ?1 AND path = ?2 AND source = ?3 AND target = ?4)
       ON CONFLICT (day, path, source, target) DO UPDATE SET clicks = clicks + 1`,
    )
      .bind(new Date().toISOString().slice(0, 10), path, source, target, MAX_ROWS_PER_DAY)
      .run();
  } catch {
    // The visitor is on their way to a download; a lost count is not their problem.
    return reply(503);
  }
  return reply(204);
};
