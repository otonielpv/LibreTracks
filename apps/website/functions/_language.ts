/** Home page of each translated locale. English lives at `/` itself. */
const LOCALE_HOMES: Record<string, string> = { es: "/es/", pt: "/pt/" };

/**
 * Best match between the browser's `Accept-Language` and the languages the site
 * has. Regional variants count as their base language (`es-MX` is `es`), and
 * anything we do not translate falls back to English.
 */
export function preferredLanguage(header: string | null): string {
  const ranked = (header ?? "")
    .split(",")
    .map((entry) => {
      const [tag, ...params] = entry.trim().toLowerCase().split(";");
      const q = params.map((param) => param.trim()).find((param) => param.startsWith("q="));
      return { language: tag.trim().split("-")[0], quality: q ? Number(q.slice(2)) : 1 };
    })
    .filter(({ quality }) => quality > 0)
    // Stable sort: equal weights keep the order the browser sent them in.
    .sort((a, b) => b.quality - a.quality);
  return ranked.find(({ language }) => language === "en" || Object.hasOwn(LOCALE_HOMES, language))?.language ?? "en";
}

/**
 * Where a visit to `/` should go instead, or null to serve the English home.
 *
 * Arriving from another page of this site never redirects: that is someone
 * picking "English" in the language menu, or pressing the logo on an English
 * page, and sending them back would make the English home unreachable. It is
 * read from the request instead of a cookie because the site sets none.
 *
 * Googlebot sends no `Accept-Language`, so it keeps seeing the English page at
 * `/` and reaches the others through hreflang.
 */
export function localeHomeRedirect(request: Request): string | null {
  if (request.method !== "GET" && request.method !== "HEAD") return null;
  const url = new URL(request.url);
  if (url.pathname !== "/") return null;
  if (request.headers.get("Sec-Fetch-Site") === "same-origin") return null;
  if (request.headers.get("Referer")?.startsWith(`${url.origin}/`)) return null;

  const home = LOCALE_HOMES[preferredLanguage(request.headers.get("Accept-Language"))];
  return home ? `${url.origin}${home}${url.search}` : null;
}
