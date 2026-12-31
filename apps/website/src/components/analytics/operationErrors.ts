import { operationLabels } from "./operationLabels";

const CATEGORIES = ["fixable", "unclassified", "environment", "user"] as const;
type Category = (typeof CATEGORIES)[number];

type OperationStats = {
  operation: string;
  failedDevices: number;
  success: number;
  error: number;
  degraded: number;
  cancelled: number;
  reliability: number | null;
};
type ErrorStats = {
  operation: string;
  outcome: "error" | "degraded";
  source: string;
  command: string;
  code: string;
  category: Category;
  osCode: number | null;
  hint: string;
  site: string;
  total: number;
  devices: number;
  versions: string[];
  systems: string[];
  extensions: string[];
  suspects: Array<{ trait: string; failureShare: number; successShare: number }>;
  firstSeen: number;
  lastSeen: number;
};
type Payload = { operations: OperationStats[]; errors: ErrorStats[]; truncated: boolean };

const SYSTEMS: Record<string, string> = {
  windows: "Windows", macos: "macOS", linux: "Linux", android: "Android", ios: "iOS",
};

// Kept across reloads of the page data, so changing the range or a filter does
// not throw away what the reader was looking at.
const view = { category: "all" as Category | "all", operation: "", search: "" };

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  options: { className?: string; text?: string } = {},
  ...children: Node[]
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  if (options.className) element.className = options.className;
  if (options.text !== undefined) element.textContent = options.text;
  element.append(...children);
  return element;
}

function headRow(table: HTMLTableElement, titles: string[]): void {
  const row = table.createTHead().insertRow();
  for (const title of titles) {
    const cell = el("th", { text: title });
    cell.scope = "col";
    row.append(cell);
  }
}

/**
 * Reliability per operation and the classified errors behind it. Loads on its
 * own, like the site clicks, so a failure here leaves the rest of the page.
 */
export function operationCards(options: {
  locale: string;
  numbers: Intl.NumberFormat;
  token: string;
  /** Range and cross-filters, exactly as sent to `product-stats`. */
  query: URLSearchParams;
}): HTMLElement[] {
  const { locale, numbers, token, query } = options;
  const labels = operationLabels[locale] ?? operationLabels.es;
  const t = (key: string) => labels[key] ?? key;
  const percent = (value: number) =>
    new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(value);
  const dates = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });

  const errorsCard = el("article", { className: "analytics-card analytics-errors" });
  errorsCard.append(el("h3", { text: t("errorsTitle") }), el("p", { className: "stats-muted", text: t("errorsNote") }));
  const status = el("p", { text: t("loading") });
  status.setAttribute("role", "status");
  errorsCard.append(status);
  const reliabilityCard = el("article", { className: "analytics-card analytics-errors" });
  reliabilityCard.hidden = true;

  const renderReliability = (operations: OperationStats[]) => {
    const table = el("table");
    headRow(table, ["operation", "reliability", "errors", "degradedShort", "cancelled", "affected"].map(t));
    const body = table.createTBody();
    for (const row of operations) {
      const line = body.insertRow();
      const name = el("th", { text: t(row.operation) });
      name.scope = "row";
      line.append(name);
      line.insertCell().textContent = row.reliability === null ? "–" : `${percent(row.reliability)}%`;
      for (const value of [row.error, row.degraded, row.cancelled, row.failedDevices]) {
        line.insertCell().textContent = numbers.format(value);
      }
    }
    const scroll = el("div", { className: "analytics-errors-scroll" }, table);
    scroll.tabIndex = 0;
    scroll.setAttribute("role", "region");
    scroll.setAttribute("aria-label", t("reliabilityTitle"));
    reliabilityCard.append(
      el("h3", { text: t("reliabilityTitle") }),
      el("p", { className: "stats-muted", text: t("reliabilityNote") }),
      scroll,
    );
    reliabilityCard.hidden = false;
  };

  const detail = (row: ErrorStats): HTMLElement => {
    const box = el("div", { className: "analytics-error-detail" });
    for (const suspect of row.suspects) {
      box.append(
        el("p", {
          className: "analytics-error-suspect",
          text: t("suspect")
            .replace("{trait}", t(suspect.trait))
            .replace("{failure}", percent(suspect.failureShare))
            .replace("{success}", percent(suspect.successShare)),
        }),
      );
    }
    const values: Array<[string, string]> = [
      ["command", row.command],
      ["source", t(`source_${row.source}`)],
      ["osCode", row.osCode === null ? "" : String(row.osCode)],
      ["hint", row.hint],
      ["site", row.site],
      ["extensions", row.extensions.join(", ")],
      ["firstSeen", dates.format(row.firstSeen)],
      ["lastSeen", dates.format(row.lastSeen)],
    ];
    const definitions = el("dl");
    for (const [key, value] of values) {
      if (value) definitions.append(el("dt", { text: t(`detail_${key}`) }), el("dd", { text: value }));
    }
    box.append(definitions);
    return box;
  };

  const renderErrors = ({ errors, truncated }: Payload) => {
    status.textContent = truncated ? t("truncated") : "";
    const controls = el("div", { className: "analytics-error-controls" });
    const buttons = (["all", ...CATEGORIES] as const).map((category) => {
      const button = el("button");
      button.type = "button";
      button.addEventListener("click", () => {
        view.category = category;
        refresh();
      });
      return { category, button };
    });
    const group = el("div", { className: "analytics-error-categories" }, ...buttons.map(({ button }) => button));
    group.setAttribute("role", "group");
    group.setAttribute("aria-label", t("category"));

    const select = el("select");
    select.setAttribute("aria-label", t("operation"));
    const present = [...new Set(errors.map((row) => row.operation))]
      .sort((left, right) => t(left).localeCompare(t(right), locale));
    if (!present.includes(view.operation)) view.operation = "";
    select.append(new Option(t("allOperations"), ""), ...present.map((key) => new Option(t(key), key)));
    select.value = view.operation;
    select.addEventListener("change", () => {
      view.operation = select.value;
      refresh();
    });
    const search = el("input");
    search.type = "search";
    search.placeholder = t("search");
    search.setAttribute("aria-label", t("search"));
    search.value = view.search;
    search.addEventListener("input", () => {
      view.search = search.value;
      refresh();
    });
    const copyButton = el("button", { text: t("copyRows") });
    copyButton.type = "button";
    copyButton.addEventListener("click", async () => {
      const columns = [
        "operation", "outcome", "category", "code", "osCode", "command", "source", "hint", "site",
        "devices", "total", "versions", "systems", "extensions", "suspects",
      ] as const;
      const text = [
        columns.join("\t"),
        ...visible().map((row) =>
          columns
            .map((key) =>
              key === "suspects"
                ? row.suspects.map((suspect) => `${suspect.trait} ${suspect.failureShare}/${suspect.successShare}`).join("; ")
                : String(row[key] ?? ""),
            )
            .join("\t"),
        ),
      ].join("\n");
      try {
        await navigator.clipboard.writeText(text);
        copyButton.textContent = t("copied");
      } catch {
        copyButton.textContent = t("copyFailed");
      }
      window.setTimeout(() => (copyButton.textContent = t("copyRows")), 2_000);
    });
    controls.append(group, select, search, copyButton);

    const table = el("table");
    headRow(table, ["reason", "category", "devices", "times", "versions", "systems"].map(t));
    const body = table.createTBody();
    const empty = el("p", { className: "stats-muted", text: t("noMatches") });
    empty.setAttribute("role", "status");
    const scroll = el("div", { className: "analytics-errors-scroll" }, table, empty);
    scroll.tabIndex = 0;
    scroll.setAttribute("role", "region");
    scroll.setAttribute("aria-label", t("errorsTitle"));

    const searchable = new Map(
      errors.map((row) => [
        row,
        [t(row.operation), t(row.code), row.code, row.command, row.hint, row.site, ...row.versions, ...row.systems]
          .join(" ").toLocaleLowerCase(locale),
      ]),
    );
    const matches = (row: ErrorStats) =>
      (!view.operation || row.operation === view.operation) &&
      (searchable.get(row) ?? "").includes(view.search.trim().toLocaleLowerCase(locale));
    const visible = () =>
      errors.filter((row) => matches(row) && (view.category === "all" || row.category === view.category));

    function refresh(): void {
      for (const { category, button } of buttons) {
        const count = errors.filter((row) => matches(row) && (category === "all" || row.category === category)).length;
        button.textContent = `${t(`category_${category}`)} (${numbers.format(count)})`;
        button.setAttribute("aria-pressed", String(view.category === category));
      }
      body.replaceChildren();
      const rows = visible();
      for (const row of rows) {
        const line = body.insertRow();
        const toggle = el("button", { className: "analytics-error-toggle" });
        toggle.type = "button";
        toggle.setAttribute("aria-expanded", "false");
        toggle.append(
          el("strong", { text: t(row.code) }),
          el("small", { text: row.outcome === "degraded" ? `${t(row.operation)} · ${t("degraded")}` : t(row.operation) }),
        );
        const name = el("th", {}, toggle);
        name.scope = "row";
        line.append(name);
        line.insertCell().append(
          el("span", { className: `analytics-error-badge is-${row.category}`, text: t(`category_${row.category}`) }),
        );
        line.insertCell().textContent = numbers.format(row.devices);
        line.insertCell().textContent = numbers.format(row.total);
        line.insertCell().textContent = row.versions.join(", ");
        line.insertCell().textContent = row.systems.map((key) => SYSTEMS[key] ?? key).join(", ");
        let open: HTMLTableRowElement | null = null;
        toggle.addEventListener("click", () => {
          if (open) {
            open.remove();
            open = null;
          } else {
            open = el("tr");
            const cell = open.insertCell();
            cell.colSpan = 6;
            cell.append(detail(row));
            line.after(open);
          }
          toggle.setAttribute("aria-expanded", String(open !== null));
        });
      }
      table.hidden = rows.length === 0;
      empty.hidden = rows.length > 0;
    }
    refresh();
    errorsCard.append(controls, scroll);
  };

  const load = async () => {
    const response = await fetch(`/api/telemetry/operation-stats?${query}`, {
      headers: { Authorization: `Bearer ${token}` },
      cache: "no-store",
    });
    if (!response.ok) {
      const payload = (await response.json().catch(() => ({}))) as { error?: string };
      status.textContent = t(payload.error === "migration_required" ? "migration" : "unavailable");
      return;
    }
    const payload = (await response.json()) as Payload;
    if (payload.operations.length === 0) {
      status.textContent = t("empty");
      return;
    }
    renderErrors(payload);
    renderReliability(payload.operations);
  };
  void load().catch(() => {
    status.textContent = t("unavailable");
  });
  return [errorsCard, reliabilityCard];
}
