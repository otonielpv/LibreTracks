/// <reference types="@cloudflare/workers-types" />

import { appStoreConnectJwt } from "./_crypto.ts";

export const APP_STORE_ID = "6811346212";
/** First month on the App Store. */
const APPLE_FIRST_MONTH = "2026-09";

/**
 * Storefronts whose ratings are summed. Apple keeps ratings per country and
 * has no global total, so the site adds them up. Each lookup is one
 * subrequest; this list stays well under the Workers limit per invocation.
 * Add a country here when App Store Connect shows ratings from it.
 */
export const APPLE_COUNTRIES = [
  "us", "mx", "es", "co", "ar", "cl", "pe", "ec", "gt", "ve", "bo", "py",
  "uy", "cr", "pa", "do", "hn", "sv", "ni", "br", "pt", "gb", "ca", "de",
  "fr", "it", "au",
];

export type CountryRating = { count: number; average: number };
export type AppleRatings = Record<string, CountryRating>;

/** How far a round over the storefronts has got. Kept in store_cache. */
export type AppleProgress = {
  /** When each country last answered (ms). */
  checked: Record<string, number>;
  /** Countries that did not answer in the last batch, with the reason. */
  failed: Record<string, string>;
  /** More countries are due: go on soon instead of after a whole TTL. */
  pending: boolean;
};

/** What store_cache keeps under `appleRatings`. */
export type AppleRatingsCache = AppleProgress & { countries: AppleRatings };

/** Rows written before `failed` existed are the bare country map. */
export function readAppleRatings(cached: unknown): AppleRatings {
  if (!cached || typeof cached !== "object") return {};
  return "countries" in cached ? (cached as AppleRatingsCache).countries : (cached as AppleRatings);
}

/**
 * Countries per invocation. Do not move these reads to itunes.apple.com
 * (/lookup, /rss/customerreviews): it answers 403 to Cloudflare unless
 * somebody else has just asked for the same URL and it is in Apple's cache,
 * so it looks fine right after trying it by hand and then fails.
 */
export const APPLE_BATCH = 7;
/** Below the 6 h TTL, since the batches of a round are spread over minutes. */
const RECHECK_AFTER = 4 * 3_600_000;

/**
 * Fetches one page per storefront, for the batch of countries that have waited
 * longest, and hands it to `use`. A country that fails keeps its old data and
 * its place at the front of the queue. Asking for all of them at once and
 * swallowing the 403s froze the rating count for a month (Nov-Dec 2026).
 */
async function eachCountry(
  previous: unknown,
  url: (country: string) => string,
  use: (country: string, body: string) => void,
): Promise<AppleProgress> {
  const checked = { ...(previous as Partial<AppleProgress> | null)?.checked };
  const now = Date.now();
  const due = APPLE_COUNTRIES.filter((country) => now - (checked[country] ?? 0) > RECHECK_AFTER).sort(
    (a, b) => (checked[a] ?? 0) - (checked[b] ?? 0),
  );
  const failed: Record<string, string> = {};
  await Promise.all(
    due.slice(0, APPLE_BATCH).map(async (country) => {
      try {
        const response = await fetch(url(country));
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        use(country, await response.text());
        checked[country] = now;
      } catch (error) {
        failed[country] = error instanceof Error ? error.message : String(error);
      }
    }),
  );
  if (Object.keys(failed).length) console.warn("store stats: App Store requests failed", JSON.stringify(failed));
  return { checked, failed, pending: due.length > APPLE_BATCH };
}

/**
 * Reads the rating count per storefront from the lookup the App Store itself
 * uses. A country that fails, or answers without a count, keeps its previous
 * value, so one bad answer never shrinks the total.
 */
export async function fetchAppleRatings(previous: unknown): Promise<AppleRatingsCache> {
  const countries: AppleRatings = { ...readAppleRatings(previous) };
  type Lookup = { results?: Record<string, { userRating?: { ratingCount?: number; value?: number } }> };
  const progress = await eachCountry(
    previous,
    (country) =>
      "https://uclient-api.itunes.apple.com/WebObjects/MZStorePlatform.woa/wa/lookup" +
      `?version=2&id=${APP_STORE_ID}&p=lockup&caller=P6&platform=iphone&cc=${country}`,
    (country, body) => {
      const rating = (JSON.parse(body) as Lookup).results?.[APP_STORE_ID]?.userRating;
      if (typeof rating?.ratingCount !== "number") throw new Error("no rating count");
      if (rating.ratingCount > 0) countries[country] = { count: rating.ratingCount, average: rating.value ?? 0 };
      else delete countries[country];
    },
  );
  return { countries, ...progress };
}

export type AppleReview = {
  id: string;
  store: "appstore";
  country: string;
  author: string;
  rating: number;
  date: string;
  language: string;
  title?: string;
  text: string;
};

/** What store_cache keeps under `appleReviews`. */
export type AppleReviewsCache = AppleProgress & { items: AppleReview[] };

// No one-letter words: some people s p a c e  o u t their titles.
const COMMON_WORDS: Record<string, RegExp> = {
  es: /\b(el|la|los|las|es|una|muy|para|con|que|mejor|gracias|excelente|aplicaci[oó]n|buena)\b/giu,
  pt: /\b(os|um|uma|muito|para|com|que|melhor|obrigad[oa]|excelente|aplicativo|boa|não)\b/giu,
  en: /\b(the|is|an|and|very|for|with|to|it|this|best|great|thanks|good)\b/giu,
};
const COUNTRY_LANGUAGE: Record<string, string> = {
  br: "pt", pt: "pt", us: "en", gb: "en", ca: "en", au: "en", de: "de", fr: "fr", it: "it",
};

/** Apple does not say the language: count common words, else trust the country. */
export function guessLanguage(text: string, country: string): string {
  const home = COUNTRY_LANGUAGE[country] ?? "es";
  let best = home;
  let most = text.match(COMMON_WORDS[home] ?? /$^/g)?.length ?? 0;
  for (const [language, words] of Object.entries(COMMON_WORDS)) {
    const count = text.match(words)?.length ?? 0;
    if (count > most) [best, most] = [language, count];
  }
  return best;
}

type PageReview = {
  id: string;
  title?: string;
  contents: string;
  rating: number;
  reviewerName: string;
  date: string;
};
type ProductPage = {
  data: { data: { shelfMapping?: { allProductReviews?: { items: { review?: PageReview }[] } } } }[];
};

/**
 * Reads the reviews in the public App Store page of each storefront. Reviews
 * already known are kept, since the page only carries some of them; one its
 * author edited is replaced.
 */
export async function fetchAppleReviews(previous: AppleReviewsCache | null): Promise<AppleReviewsCache> {
  const items = new Map((previous?.items ?? []).map((review) => [review.id, review]));
  const progress = await eachCountry(
    previous,
    (country) => `https://apps.apple.com/${country}/app/id${APP_STORE_ID}?see-all=reviews`,
    (country, body) => {
      const json = /<script[^>]*id="serialized-server-data"[^>]*>(.*?)<\/script>/s.exec(body)?.[1];
      const shelves = json && (JSON.parse(json) as ProductPage).data?.[0]?.data?.shelfMapping;
      if (!shelves) throw new Error("unexpected page");
      for (const { review } of shelves.allProductReviews?.items ?? []) {
        if (!review) continue;
        const title = review.title?.trim();
        const text = review.contents.trim();
        items.set(`appstore-${review.id}`, {
          id: `appstore-${review.id}`,
          store: "appstore",
          country: country.toUpperCase(),
          author: review.reviewerName.trim(),
          rating: review.rating,
          date: review.date.slice(0, 10),
          language: guessLanguage(`${title ?? ""} ${text}`, country),
          ...(title ? { title } : {}),
          text,
        });
      }
    },
  );
  return { items: [...items.values()], ...progress };
}

/**
 * Live reviews plus the seeded ones the pages do not carry. An account can
 * only review an app once per storefront, so country and author identify it.
 */
export function mergeAppleReviews<T extends { country?: string; author: string | null }>(
  live: AppleReview[],
  seeded: T[],
): (AppleReview | T)[] {
  const key = (review: { country?: string; author: string | null }) =>
    `${review.country}/${review.author?.toLowerCase()}`;
  const known = new Set(live.map(key));
  return [...live, ...seeded.filter((review) => !known.has(key(review)))];
}

export type AppleEnv = {
  ASC_KEY_ID?: string;
  ASC_ISSUER_ID?: string;
  ASC_PRIVATE_KEY?: string;
  ASC_VENDOR_NUMBER?: string;
};

/** Product types that are a first download of the app (not 7F updates, not 3F redownloads). */
const FIRST_DOWNLOAD_TYPES = new Set(["1", "1F", "1T"]);

async function gunzipText(body: ArrayBuffer): Promise<string> {
  const stream = new Response(body).body!.pipeThrough(new DecompressionStream("gzip"));
  return new Response(stream).text();
}

export function sumFirstDownloads(tsv: string): number {
  const [header, ...rows] = tsv.trim().split("\n");
  const columns = header.split("\t");
  const type = columns.indexOf("Product Type Identifier");
  const units = columns.indexOf("Units");
  const appleId = columns.indexOf("Apple Identifier");
  let total = 0;
  for (const row of rows) {
    const cells = row.split("\t");
    if (appleId >= 0 && cells[appleId] && cells[appleId] !== APP_STORE_ID) continue;
    if (!FIRST_DOWNLOAD_TYPES.has(cells[type])) continue;
    total += Number(cells[units]) || 0;
  }
  return total;
}

/** null = no report (Apple answers 404 for a period without sales or not generated yet). */
async function salesReport(
  env: Required<AppleEnv>,
  frequency: "MONTHLY" | "DAILY",
  date: string,
): Promise<number | null> {
  const query = new URLSearchParams({
    "filter[frequency]": frequency,
    "filter[reportType]": "SALES",
    "filter[reportSubType]": "SUMMARY",
    "filter[vendorNumber]": env.ASC_VENDOR_NUMBER,
    "filter[version]": "1_0",
    "filter[reportDate]": date,
  });
  // Apple sometimes answers 401 to a valid token; a fresh one usually works.
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const jwt = await appStoreConnectJwt(env.ASC_KEY_ID, env.ASC_ISSUER_ID, env.ASC_PRIVATE_KEY);
    const response = await fetch(`https://api.appstoreconnect.apple.com/v1/salesReports?${query}`, {
      headers: { authorization: `Bearer ${jwt}`, accept: "application/a-gzip" },
    });
    if (response.status === 401) continue;
    if (response.status === 404) return null;
    if (!response.ok) throw new Error(`salesReports ${response.status}`);
    return sumFirstDownloads(await gunzipText(await response.arrayBuffer()));
  }
  throw new Error("salesReports 401");
}

function monthsBetween(first: string, last: string): string[] {
  const months: string[] = [];
  let [year, month] = first.split("-").map(Number);
  const [lastYear, lastMonth] = last.split("-").map(Number);
  while (year < lastYear || (year === lastYear && month <= lastMonth)) {
    months.push(`${year}-${String(month).padStart(2, "0")}`);
    month += 1;
    if (month > 12) {
      month = 1;
      year += 1;
    }
  }
  return months;
}

const DAY_MS = 86_400_000;
/** Daily reports show up a day or two late; a 404 younger than this is "not yet". */
const DAILY_REPORT_DELAY_DAYS = 3;
/** Subrequest budget for one sync; the rest waits for the next one. */
const MAX_REPORTS_PER_SYNC = 12;

/**
 * Brings store_downloads up to date for the App Store: one MONTHLY row per
 * closed month and, until Apple publishes that, one row per day. Reports
 * already stored are never fetched again.
 */
/** Returns false when the subrequest budget ran out before everything was fetched. */
export async function syncAppleDownloads(db: D1Database, env: AppleEnv, now = Date.now()): Promise<boolean> {
  if (!env.ASC_KEY_ID || !env.ASC_ISSUER_ID || !env.ASC_PRIVATE_KEY || !env.ASC_VENDOR_NUMBER) {
    throw new Error("App Store Connect secrets missing");
  }
  const credentials = env as Required<AppleEnv>;
  const stored = await db
    .prepare("SELECT period FROM store_downloads WHERE store = 'appstore'")
    .all<{ period: string }>();
  const have = new Set(stored.results.map((row) => row.period));
  const today = new Date(now).toISOString().slice(0, 10);
  const currentMonth = today.slice(0, 7);
  let budget = MAX_REPORTS_PER_SYNC;

  for (const month of monthsBetween(APPLE_FIRST_MONTH, currentMonth)) {
    if (have.has(month)) continue;
    if (budget <= 0) return false;
    if (month !== currentMonth) {
      budget -= 1;
      const units = await salesReport(credentials, "MONTHLY", month);
      if (units !== null) {
        await db.batch([
          db.prepare("INSERT OR REPLACE INTO store_downloads (store, period, downloads) VALUES ('appstore', ?, ?)").bind(month, units),
          db.prepare("DELETE FROM store_downloads WHERE store = 'appstore' AND period LIKE ?").bind(`${month}-%`),
        ]);
        continue;
      }
    }
    // No monthly report yet: count the month day by day.
    const [year, monthNumber] = month.split("-").map(Number);
    const daysInMonth = new Date(Date.UTC(year, monthNumber, 0)).getUTCDate();
    for (let day = 1; day <= daysInMonth; day += 1) {
      const date = `${month}-${String(day).padStart(2, "0")}`;
      if (date >= today) break;
      if (have.has(date)) continue;
      if (budget <= 0) return false;
      budget -= 1;
      const units = await salesReport(credentials, "DAILY", date);
      const ageDays = (now - Date.parse(`${date}T00:00:00Z`)) / DAY_MS;
      if (units === null && ageDays < DAILY_REPORT_DELAY_DAYS) continue;
      await db
        .prepare("INSERT OR REPLACE INTO store_downloads (store, period, downloads) VALUES ('appstore', ?, ?)")
        .bind(date, units ?? 0)
        .run();
    }
  }
  return true;
}
