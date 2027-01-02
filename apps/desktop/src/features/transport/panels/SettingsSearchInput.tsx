import { useTranslation } from "react-i18next";

/** The search box on top of every settings tab (see useSettingsSearch). */
export function SettingsSearchInput({ query, onChange }: { query: string; onChange: (query: string) => void }) {
  const { t } = useTranslation();
  const label = t("transport.settingsModal.search", { defaultValue: "Buscar en ajustes…" });
  return (
    <input
      type="search"
      className="lt-settings-search"
      value={query}
      placeholder={label}
      aria-label={label}
      onChange={(event) => onChange(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === "Escape" && query) {
          event.stopPropagation();
          onChange("");
        }
      }}
    />
  );
}
