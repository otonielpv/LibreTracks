import { useEffect, type RefObject } from "react";

/** Lowercase and strip accents so "tamano" finds "Tamaño". */
export function normalizeSearchText(text: string): string {
  return text.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase().trim();
}

/**
 * Settings search. While `query` is set, SettingsPanel mounts every tab panel
 * at once; this hook then hides, in the DOM, each field (`.lt-settings-field`)
 * whose text does not contain the query, and each panel left with none. It
 * works on the rendered text so a new setting is searchable with no registry.
 * Panels get a title (data-lt-search-title) that CSS shows as a heading.
 * Returns nothing: the matching is a side effect on the container.
 */
export function useSettingsSearch(
  containerRef: RefObject<HTMLElement | null>,
  query: string,
  tabLabels: Readonly<Record<string, string>>,
) {
  useEffect(() => {
    const root = containerRef.current;
    if (!root) return;
    const needle = normalizeSearchText(query);
    const panels = Array.from(root.querySelectorAll<HTMLElement>('[role="tabpanel"]'));
    const reset = () => {
      for (const el of root.querySelectorAll<HTMLElement>("[data-lt-search-hidden]")) {
        el.removeAttribute("data-lt-search-hidden");
      }
      for (const panel of panels) panel.removeAttribute("data-lt-search-title");
    };
    reset();
    if (!needle) return reset;
    for (const panel of panels) {
      const id = panel.id.replace("lt-settings-panel-", "");
      panel.setAttribute("data-lt-search-title", tabLabels[id] ?? id);
      const fields = Array.from(panel.querySelectorAll<HTMLElement>(".lt-settings-field")).filter(
        (el) => !el.parentElement?.closest(".lt-settings-field"),
      );
      const titleMatches = normalizeSearchText(tabLabels[id] ?? "").includes(needle);
      let visible = 0;
      for (const field of fields) {
        const hit = titleMatches || normalizeSearchText(field.textContent ?? "").includes(needle);
        if (hit) visible += 1;
        else field.setAttribute("data-lt-search-hidden", "");
      }
      // Panels without recognisable fields match on their whole text.
      const panelHit =
        fields.length > 0
          ? visible > 0
          : titleMatches || normalizeSearchText(panel.textContent ?? "").includes(needle);
      if (!panelHit) panel.setAttribute("data-lt-search-hidden", "");
    }
    return reset;
  }, [containerRef, query, tabLabels]);
}
