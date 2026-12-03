import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  deleteUnusedLibraryAssets,
  listUnusedLibraryAssets,
  type UnusedLibraryAsset,
} from "@libretracks/shared/desktopApi";
import { formatUserFacingError } from "../errors/formatTransportError";

function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 MB";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(unit >= 2 ? 1 : 0)} ${units[unit]}`;
}

/**
 * Ajustes › Almacenamiento › «Limpiar datos de la sesión»: el audio de la
 * biblioteca que ninguna canción usa (ni lo que se puede recuperar con
 * deshacer). Borrarlo libera disco y aligera el `.ltset` al exportar.
 */
export function SessionCleanupField() {
  const { t } = useTranslation();
  const [assets, setAssets] = useState<UnusedLibraryAsset[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setAssets(await listUnusedLibraryAssets());
    } catch {
      // Sin sesión abierta no hay nada que limpiar.
      setAssets([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const total = (assets ?? []).reduce((sum, asset) => sum + asset.sizeBytes, 0);

  const clean = async () => {
    if (!assets || assets.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const result = await deleteUnusedLibraryAssets(assets.map((asset) => asset.filePath));
      setMessage(
        t("transport.settingsModal.cleanupDone", {
          count: result.deleted,
          size: formatBytes(result.freedBytes),
        }),
      );
      await refresh();
    } catch (cause) {
      setError(formatUserFacingError(cause, t));
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  return (
    <div className="lt-settings-field">
      <span className="lt-settings-field-label">{t("transport.settingsModal.cleanupTitle")}</span>
      <small>{t("transport.settingsModal.cleanupDescription")}</small>
      <div className="lt-cache-control-row">
        <span>
          {assets === null
            ? t("transport.settingsModal.cleanupLoading")
            : assets.length === 0
              ? t("transport.settingsModal.cleanupNothing")
              : t("transport.settingsModal.cleanupSummary", { count: assets.length, size: formatBytes(total) })}
        </span>
        {assets && assets.length > 0 ? (
          confirming ? (
            <>
              <button type="button" className="lt-secondary-button" disabled={busy} onClick={() => void clean()}>
                {t("transport.settingsModal.cleanupConfirm", { count: assets.length })}
              </button>
              <button
                type="button"
                className="lt-secondary-button"
                disabled={busy}
                onClick={() => setConfirming(false)}
              >
                {t("transport.settingsModal.cleanupCancel")}
              </button>
            </>
          ) : (
            <button
              type="button"
              className="lt-secondary-button"
              disabled={busy}
              onClick={() => {
                setMessage(null);
                setConfirming(true);
              }}
            >
              {t("transport.settingsModal.cleanupAction")}
            </button>
          )
        ) : null}
      </div>
      {confirming && assets ? (
        <ul className="lt-cleanup-list">
          {assets.slice(0, 12).map((asset) => (
            <li key={asset.filePath}>
              {asset.filePath} <small>({formatBytes(asset.sizeBytes)})</small>
            </li>
          ))}
          {assets.length > 12 ? (
            <li>{t("transport.settingsModal.cleanupMore", { count: assets.length - 12 })}</li>
          ) : null}
        </ul>
      ) : null}
      {message ? <small role="status">{message}</small> : null}
      {error ? <small className="lt-guide-prompt-error">{error}</small> : null}
    </div>
  );
}
