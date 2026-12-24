import { useTranslation } from "react-i18next";
import { languageDisplayName } from "@libretracks/shared/i18n/locales";
import type {
  LanguageCatalogEntry,
  LanguagePackKind,
  LanguagePackState,
} from "@libretracks/shared/models";

import { formatStorageError, formatUserFacingError } from "../transport/errors/formatTransportError";
import {
  downloadLanguagePack,
  refreshLanguagesCatalog,
  removeLanguagePack,
} from "./languagePacks";
import { useLanguagesStore } from "./languagesStore";
import "./languages.css";

type Props = {
  selectedLocale: string;
  onLocaleChange: (value: string) => void;
  disabled: boolean;
};

const KINDS: readonly LanguagePackKind[] = ["texts", "voice"];

/**
 * Settings › General: languages that do not come with the app. The list is
 * asked for on demand, so opening Settings never touches the network.
 */
export function LanguagePacksField({ selectedLocale, onLocaleChange, disabled }: Props) {
  const { t } = useTranslation();
  const { catalog, offline, loadingCatalog, error } = useLanguagesStore();

  return (
    <div className="lt-settings-field">
      <span className="lt-settings-field-label">{t("languages.title")}</span>
      <small>{t("languages.help")}</small>
      {catalog && catalog.length > 0 ? (
        <ul className="lt-language-packs">
          {catalog.map((entry) => (
            <LanguageRow
              key={entry.code}
              entry={entry}
              selectedLocale={selectedLocale}
              onLocaleChange={onLocaleChange}
              disabled={disabled}
            />
          ))}
        </ul>
      ) : null}
      {catalog && !catalog.length && !offline ? <small>{t("languages.empty")}</small> : null}
      {offline ? <small role="status">{t("languages.offline")}</small> : null}
      {error ? (
        <small role="alert" className="lt-language-packs-error">
          {formatStorageError(String(error), t) ?? formatUserFacingError(error, t)}
        </small>
      ) : null}
      {!catalog || offline ? (
        <button
          type="button"
          className="lt-secondary-button"
          disabled={loadingCatalog}
          onClick={() => void refreshLanguagesCatalog()}
        >
          {t(loadingCatalog ? "languages.loading" : catalog ? "languages.retry" : "languages.show")}
        </button>
      ) : null}
    </div>
  );
}

function LanguageRow({
  entry,
  selectedLocale,
  onLocaleChange,
  disabled,
}: Props & { entry: LanguageCatalogEntry }) {
  const { t } = useTranslation();
  const name = languageDisplayName(entry.code);

  // Downloading the texts is asking to see the app in that language.
  const download = async (kind: LanguagePackKind, update: boolean) => {
    const done = await downloadLanguagePack(entry.code, kind, selectedLocale || null);
    if (done && kind === "texts" && !update) onLocaleChange(entry.code);
  };
  const remove = async (kind: LanguagePackKind) => {
    const inUse = kind === "texts" && selectedLocale === entry.code;
    const done = await removeLanguagePack(entry.code, kind, inUse ? null : selectedLocale || null);
    if (done && inUse) onLocaleChange("");
  };

  return (
    <li>
      <span className="lt-language-packs-name" lang={entry.code}>
        {name}
      </span>
      {KINDS.map((kind) => (
        <PackControls
          key={kind}
          kind={kind}
          name={name}
          pack={entry[kind]}
          detail={
            kind === "texts" && entry.texts.available && entry.progress < 100
              ? t("languages.progress", { percent: entry.progress })
              : null
          }
          code={entry.code}
          disabled={disabled}
          onDownload={(update) => void download(kind, update)}
          onRemove={() => void remove(kind)}
        />
      ))}
    </li>
  );
}

function PackControls({
  kind,
  name,
  pack,
  detail,
  code,
  disabled,
  onDownload,
  onRemove,
}: {
  kind: LanguagePackKind;
  name: string;
  pack: LanguagePackState;
  detail: string | null;
  code: string;
  disabled: boolean;
  onDownload: (update: boolean) => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const busy = useLanguagesStore((state) => state.busy);
  if (!pack.available && !pack.installed) return null;
  const mine = busy?.code === code && busy.kind === kind;
  const label = t(`languages.${kind}`);
  const button = (action: "download" | "update" | "remove", onClick: () => void) => (
    <button
      type="button"
      className="lt-link-button"
      disabled={disabled || busy !== null}
      aria-label={t(`languages.${action}Aria`, { pack: label, language: name })}
      onClick={onClick}
    >
      {t(`languages.${action}`)}
    </button>
  );
  const megabytes = pack.sizeBytes / (1024 * 1024);

  return (
    <div className="lt-language-packs-row">
      <span>
        {label}
        {detail ? ` · ${detail}` : null}
        {!pack.installed && megabytes >= 1 ? ` · ${Math.round(megabytes)} MB` : null}
      </span>
      {mine ? (
        <span role="status">{busy.percent}%</span>
      ) : (
        <span className="lt-language-packs-actions">
          {!pack.installed ? button("download", () => onDownload(false)) : null}
          {pack.outdated ? button("update", () => onDownload(true)) : null}
          {pack.installed ? button("remove", onRemove) : null}
        </span>
      )}
    </div>
  );
}
