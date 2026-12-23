/**
 * Which store reviews are quoted and how they read. Shared by the build
 * (StoreProof.astro) and the browser, which redraws the carousel with the
 * reviews of /api/store/stats because the site is only redeployed at each
 * release. Keep this file free of data imports: it ships to the browser.
 */
export type StoreReview = {
  id: string;
  store: "appstore" | "play";
  author: string | null;
  rating: number;
  date: string;
  language: string | null;
  country?: string;
  title?: string;
  text: string;
};

/** Reviews to quote: 4 stars or more with any text, the page's language first, then the longest. */
export function pickQuotes(reviews: StoreReview[], lang: string, limit: number): StoreReview[] {
  const language = lang === "pt" ? "es" : lang;
  const good = reviews.filter((review) => review.rating >= 4 && review.text.trim().length > 0);
  const score = (review: StoreReview) =>
    (review.language === language ? 1000 : 0) + Math.min(review.text.length, 400) + (review.title ? 40 : 0);
  const sorted = good.slice().sort((a, b) => score(b) - score(a));
  // Alternate stores so both show up.
  const appstore = sorted.filter((review) => review.store === "appstore");
  const play = sorted.filter((review) => review.store === "play");
  const mixed: StoreReview[] = [];
  while (mixed.length < limit && (appstore.length || play.length)) {
    const next = (mixed.length % 2 === 0 ? appstore.shift() ?? play.shift() : play.shift() ?? appstore.shift())!;
    mixed.push(next);
  }
  return mixed;
}

/** "App Store · Colombia" and "23 nov 2026", in the page's locale. */
export function quoteFormatter(locale: string) {
  const countries = new Intl.DisplayNames([locale], { type: "region" });
  // Review dates are plain days (YYYY-MM-DD): format in UTC so they never shift.
  const day = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone: "UTC" });
  return {
    source(review: StoreReview): string {
      if (review.store === "play") return "Google Play";
      const country = review.country ? countries.of(review.country) : undefined;
      return country ? `App Store · ${country}` : "App Store";
    },
    date: (review: StoreReview) => day.format(new Date(review.date)),
  };
}

export const starPercent = (value: number) => `${Math.max(0, Math.min(100, (value / 5) * 100))}%`;
