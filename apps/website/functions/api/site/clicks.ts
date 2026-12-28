/// <reference types="@cloudflare/workers-types" />

import { type AnalyticsEnv, authFailure, authenticate, isMissingTable } from "../telemetry/_auth";

const DAY_MS = 86_400_000;

type Row = { landing: string; target: string; clicks: number };

/**
 * Click totals per landing page, for the private dashboard. A click made on a
 * download page is credited to the page that led there, which is the question
 * being asked: which pages bring people who download.
 */
export const onRequestGet: PagesFunction<AnalyticsEnv> = async ({ request, env }) => {
  const auth = await authenticate(request, env);
  if (auth.role === "none") return authFailure(auth.reason);

  const params = new URL(request.url).searchParams;
  const now = Date.now();
  const read = (name: string, fallback: number) => {
    const value = Number(params.get(name));
    return Number.isFinite(value) && value > 0 && value <= now + DAY_MS ? value : fallback;
  };
  const to = read("to", now);
  const from = Math.min(read("from", to - 30 * DAY_MS), to);
  const day = (ms: number) => new Date(ms).toISOString().slice(0, 10);

  let rows: Row[];
  try {
    const result = await env.TELEMETRY_DB.prepare(
      `SELECT CASE WHEN source <> '' THEN source ELSE path END AS landing, target, SUM(clicks) AS clicks
         FROM site_clicks
        WHERE day BETWEEN ?1 AND ?2
        GROUP BY landing, target`,
    )
      // `to` is exclusive: a range ending at midnight does not include that day.
      .bind(day(from), day(Math.max(from, to - 1)))
      .all<Row>();
    rows = result.results;
  } catch (error) {
    if (isMissingTable(error)) return authFailure("migration_required");
    throw error;
  }

  const pages = new Map<string, { path: string; downloadPage: number; downloads: number; targets: Record<string, number> }>();
  for (const { landing, target, clicks } of rows) {
    const page = pages.get(landing) ?? { path: landing, downloadPage: 0, downloads: 0, targets: {} };
    if (target === "download_page") page.downloadPage += clicks;
    else {
      page.downloads += clicks;
      page.targets[target] = clicks;
    }
    pages.set(landing, page);
  }
  return Response.json(
    {
      pages: [...pages.values()].sort(
        (a, b) => b.downloads - a.downloads || b.downloadPage - a.downloadPage || a.path.localeCompare(b.path),
      ),
    },
    { headers: { "Cache-Control": "private, no-store" } },
  );
};
