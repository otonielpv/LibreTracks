type Page = { path: string; downloadPage: number; downloads: number; targets: Record<string, number> };

const TARGETS = ["windows", "macos", "linux", "github", "app_store", "google_play"];
const MAX_PAGES = 25;

/**
 * Card with download clicks per page of the website. Loads on its own so a
 * failure here never takes down the product metrics.
 */
export function siteClicksCard(options: {
  copy: Record<string, string>;
  numbers: Intl.NumberFormat;
  token: string;
  from: string;
  to: string;
}): HTMLElement {
  const { copy, numbers, token, from, to } = options;
  const card = document.createElement("article");
  card.className = "analytics-card analytics-site-clicks";
  const title = document.createElement("h3");
  title.textContent = copy.siteClicks;
  const note = document.createElement("p");
  note.className = "stats-muted";
  note.textContent = copy.siteClicksNote;
  const status = document.createElement("p");
  status.setAttribute("role", "status");
  status.textContent = copy.loading;
  card.append(title, note, status);

  const load = async () => {
    const query = new URLSearchParams({ from: String(Date.parse(from)), to: String(Date.parse(to)) });
    const response = await fetch(`/api/site/clicks?${query}`, {
      headers: { Authorization: `Bearer ${token}` },
      cache: "no-store",
    });
    if (!response.ok) {
      const payload = (await response.json().catch(() => ({}))) as { error?: string };
      status.textContent = payload.error === "migration_required" ? copy.siteClicksMigration : copy.unavailable;
      return;
    }
    const { pages } = (await response.json()) as { pages: Page[] };
    if (pages.length === 0) {
      status.textContent = copy.siteClicksEmpty;
      return;
    }
    const scroll = document.createElement("div");
    scroll.className = "table-scroll";
    scroll.tabIndex = 0;
    scroll.setAttribute("role", "region");
    scroll.setAttribute("aria-label", copy.siteClicks);
    const table = document.createElement("table");
    const head = table.createTHead().insertRow();
    for (const label of [copy.siteClicksPage, copy.siteClicksDownloads, ...TARGETS.map((key) => copy[`target_${key}`]), copy.siteClicksToDownload]) {
      const cell = document.createElement("th");
      cell.scope = "col";
      cell.textContent = label;
      head.append(cell);
    }
    const body = table.createTBody();
    for (const page of pages.slice(0, MAX_PAGES)) {
      const row = body.insertRow();
      row.insertCell().textContent = page.path;
      for (const value of [page.downloads, ...TARGETS.map((key) => page.targets[key] ?? 0), page.downloadPage]) {
        row.insertCell().textContent = numbers.format(value);
      }
    }
    scroll.append(table);
    status.replaceWith(scroll);
  };
  load().catch(() => {
    status.textContent = copy.unavailable;
  });
  return card;
}
