import type { Window } from "./_filters";

export const DAY_MS = 86_400_000;
// Every telemetry insert prunes both tables past this age (see events.ts), so
// no query can reach further back however wide a range the dashboard asks for.
export const RETENTION_DAYS = 90;
const PRESET_DAYS = new Set([1, 7, 30, 90]);
// The dashboard builds "last 90 days" against its own clock, so by the time the
// request lands the retention floor has already moved past it by the round trip.
// Only a trim wider than that counts as the range having been cut short.
const CLAMP_TOLERANCE_MS = 60_000;

export type Range = Window & { clamped: boolean };

export function rate(value: number, total: number): number {
  return total > 0 ? Math.round((value / total) * 10_000) / 100 : 0;
}

// Accepts both epoch milliseconds (what the dashboard sends) and anything
// Date.parse understands, so a range stays typeable by hand in the URL.
function parseInstant(value: string | null): number | null {
  if (!value) return null;
  const parsed = /^\d+$/.test(value) ? Number(value) : Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

export function resolveRange(params: URLSearchParams, now: number): Range {
  const floor = now - RETENTION_DAYS * DAY_MS;
  const requestedFrom = parseInstant(params.get("from"));
  const requestedTo = parseInstant(params.get("to"));
  if (requestedFrom !== null && requestedTo !== null && requestedFrom < requestedTo) {
    const from = Math.max(requestedFrom, floor);
    const to = Math.min(requestedTo, now);
    // A range entirely outside retention collapses; falling through to the
    // default window beats answering with an empty dashboard and no reason.
    if (from < to) {
      const trimmed =
        from - requestedFrom > CLAMP_TOLERANCE_MS ||
        requestedTo - to > CLAMP_TOLERANCE_MS;
      return { from, to, clamped: trimmed };
    }
  }
  const requestedDays = Number(params.get("days") ?? "30");
  const days = PRESET_DAYS.has(requestedDays) ? requestedDays : 30;
  // The one-day preset means the running UTC day rather than the last 24
  // hours: devices are counted per utc_day, so a rolling window straddling
  // midnight would count the same device twice. The wider presets stay rolling.
  const from = days === 1 ? Math.floor(now / DAY_MS) * DAY_MS : now - days * DAY_MS;
  return { from, to: now, clamped: false };
}

