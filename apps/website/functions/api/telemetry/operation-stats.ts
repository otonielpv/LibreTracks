/// <reference types="@cloudflare/workers-types" />

import { type AnalyticsEnv, authenticate, authFailure, noteTokenUse } from "./_auth";
import { filterClause, parseFilters } from "./_filters";
import { type Category, categoryOf } from "./_operations";
import { rate, resolveRange } from "./_range";

/**
 * Errors and reliability per operation for the private dashboard. Separate
 * from `product-stats` so that a site whose database is not migrated yet
 * loses this card and not the whole page.
 */

type OutcomeRow = {
  operation: string;
  outcome: string;
  code: string;
  total: number;
};
type OperationDevices = { operation: string; devices: number; failedDevices: number };
type ErrorRow = {
  operation: string;
  outcome: string;
  source: string;
  command: string;
  code: string;
  osCode: number | null;
  hint: string;
  site: string;
  total: number;
  devices: number;
  versions: string;
  systems: string;
  extensions: string;
  firstSeen: number;
  lastSeen: number;
};
type TraitRow = {
  operation: string;
  outcome: string;
  code: string;
  traits: string;
  devices: number;
};

const MAX_ERRORS = 300;
// A trait is a suspect when it shows up in failures at least twice as often as
// in the same operation done right, and there is enough of both to say so.
const SUSPECT_LIFT = 2;
const SUSPECT_MIN_FAILURES = 3;
const SUSPECT_MIN_SUCCESSES = 10;
const SUSPECT_MIN_SHARE = 0.5;

type Tally = { total: number; traits: Map<string, number> };

function tally(into: Map<string, Tally>, key: string, row: TraitRow): void {
  const entry = into.get(key) ?? { total: 0, traits: new Map<string, number>() };
  entry.total += row.devices;
  for (const trait of row.traits.split(",")) {
    entry.traits.set(trait, (entry.traits.get(trait) ?? 0) + row.devices);
  }
  into.set(key, entry);
}

export type Suspect = { trait: string; failureShare: number; successShare: number };

/** Path traits over-represented in the failures of each `operation|code`. */
export function suspectTraits(rows: TraitRow[]): Map<string, Suspect[]> {
  const failures = new Map<string, Tally>();
  const successes = new Map<string, Tally>();
  for (const row of rows) {
    if (row.outcome === "success") tally(successes, row.operation, row);
    else tally(failures, `${row.operation}|${row.code}`, row);
  }
  const suspects = new Map<string, Suspect[]>();
  for (const [key, failed] of failures) {
    const good = successes.get(key.split("|", 1)[0]);
    if (!good || failed.total < SUSPECT_MIN_FAILURES || good.total < SUSPECT_MIN_SUCCESSES) continue;
    const found: Suspect[] = [];
    for (const [trait, count] of failed.traits) {
      if (trait === "plain") continue;
      const share = count / failed.total;
      const baseline = (good.traits.get(trait) ?? 0) / good.total;
      if (share >= SUSPECT_MIN_SHARE && share >= baseline * SUSPECT_LIFT) {
        found.push({ trait, failureShare: rate(count, failed.total), successShare: Math.round(baseline * 10_000) / 100 });
      }
    }
    if (found.length) {
      suspects.set(key, found.sort((left, right) => right.failureShare - left.failureShare));
    }
  }
  return suspects;
}

const list = (value: string | null) => (value ? value.split(",").filter(Boolean).sort() : []);

export const onRequestGet: PagesFunction<AnalyticsEnv> = async (context) => {
  const { env, request } = context;
  const auth = await authenticate(request, env);
  if (auth.role === "none") return authFailure(auth.reason);
  if (auth.role === "guest") context.waitUntil(noteTokenUse(env, auth.token));

  const params = new URL(request.url).searchParams;
  const range = resolveRange(params, Date.now());
  const clause = filterClause("operations", "o", parseFilters(params), range);
  const where = `o.received_at >= ? AND o.received_at < ?${clause.sql}`;
  const bound = [range.from, range.to, ...clause.params];
  const day = "o.utc_day || ':' || o.daily_device_token";
  const query = <T>(sql: string, ...extra: unknown[]) =>
    env.TELEMETRY_DB.prepare(sql).bind(...bound, ...extra).all<T>();

  let results;
  try {
    results = await Promise.all([
      query<OutcomeRow>(
        `SELECT o.operation, o.outcome, o.code, SUM(o.count) AS total
           FROM telemetry_operation_events o WHERE ${where}
          GROUP BY o.operation, o.outcome, o.code`,
      ),
      query<OperationDevices>(
        `SELECT o.operation, COUNT(DISTINCT ${day}) AS devices,
                COUNT(DISTINCT CASE WHEN o.outcome IN ('error', 'degraded') THEN ${day} END)
                  AS failedDevices
           FROM telemetry_operation_events o WHERE ${where}
          GROUP BY o.operation`,
      ),
      query<ErrorRow>(
        `SELECT o.operation, o.outcome, o.source, o.command, o.code, o.os_code AS osCode,
                o.hint, o.site, SUM(o.count) AS total, COUNT(DISTINCT ${day}) AS devices,
                GROUP_CONCAT(DISTINCT o.app_version) AS versions,
                GROUP_CONCAT(DISTINCT o.os) AS systems,
                GROUP_CONCAT(DISTINCT o.extension) AS extensions,
                MIN(o.received_at) AS firstSeen, MAX(o.received_at) AS lastSeen
           FROM telemetry_operation_events o
          WHERE ${where} AND o.outcome IN ('error', 'degraded')
          GROUP BY o.operation, o.outcome, o.source, o.command, o.code, o.os_code, o.hint, o.site
          ORDER BY devices DESC, total DESC
          LIMIT ?`,
        MAX_ERRORS + 1,
      ),
      query<TraitRow>(
        `SELECT o.operation, o.outcome, o.code, o.path_traits AS traits,
                COUNT(DISTINCT ${day}) AS devices
           FROM telemetry_operation_events o
          WHERE ${where} AND o.path_traits != '' AND o.outcome != 'cancelled'
          GROUP BY o.operation, o.outcome, o.code, o.path_traits`,
      ),
    ] as const);
  } catch (error) {
    if (/no such table/i.test(String(error))) {
      return Response.json({ error: "migration_required" }, { status: 503 });
    }
    throw error;
  }
  const [outcomes, devices, errors, traits] = results;

  const suspects = suspectTraits(traits.results);
  // A code that depends on how the path is written is ours to fix, whatever
  // its usual category: that is what an accent in a folder looks like.
  const categoryFor = (operation: string, code: string): Category =>
    suspects.has(`${operation}|${code}`) ? "fixable" : categoryOf(code);

  const operations = devices.results
    .map(({ operation, devices: total, failedDevices }) => {
      const counts = { success: 0, cancelled: 0, degraded: 0, error: 0 };
      const byCategory: Record<Category, number> = {
        fixable: 0, user: 0, environment: 0, unclassified: 0,
      };
      for (const row of outcomes.results) {
        if (row.operation !== operation) continue;
        counts[row.outcome as keyof typeof counts] += row.total;
        if (row.outcome === "error") byCategory[categoryFor(operation, row.code)] += row.total;
      }
      const attempts = counts.success + counts.error - byCategory.user;
      return {
        operation,
        devices: total,
        failedDevices,
        ...counts,
        byCategory,
        // Null without successes to compare with: many operations only report
        // failures, and "0%" would be a lie.
        reliability: counts.success > 0 ? rate(counts.success, attempts) : null,
      };
    })
    .sort((left, right) => right.failedDevices - left.failedDevices || right.error - left.error);

  return Response.json(
    {
      operations,
      truncated: errors.results.length > MAX_ERRORS,
      errors: errors.results.slice(0, MAX_ERRORS).map((row) => ({
        ...row,
        category: categoryFor(row.operation, row.code),
        suspects: suspects.get(`${row.operation}|${row.code}`) ?? [],
        versions: list(row.versions),
        systems: list(row.systems),
        extensions: list(row.extensions),
      })),
    },
    { headers: { "Cache-Control": "private, no-store" } },
  );
};
