import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  cancelRenderSongAudio,
  exportReferencePackage,
  exportReferenceSession,
  listenToSessionExportProgress,
} from "../desktopApi";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useReferenceExportStore } from "./referenceExportStore";
import "../cues/cueLibrary.css";

/**
 * «Exportar versión de referencia…»: un WAV de mezcla por canción más todo lo
 * que no es audio. El trabajo (render, derivada, empaquetado) es del backend;
 * esto solo pregunta por el clic, muestra el progreso y permite cancelar.
 */
export function ReferenceExportDialog() {
  const { t } = useTranslation();
  const target = useReferenceExportStore((state) => state.target);
  const close = useReferenceExportStore((state) => state.close);
  const [includeClick, setIncludeClick] = useState(false);
  const [running, setRunning] = useState(false);
  const [percent, setPercent] = useState(0);
  const [message, setMessage] = useState("");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (target) {
      setIncludeClick(false);
      setRunning(false);
      setPercent(0);
      setMessage("");
      setError(null);
    }
  }, [target]);

  const dismiss = () => {
    if (running) {
      void cancelRenderSongAudio();
      return;
    }
    close();
  };
  useDismissOnBack(dismiss, Boolean(target));
  if (!target) return null;

  const start = async () => {
    setRunning(true);
    setError(null);
    const unlisten = await listenToSessionExportProgress((event) => {
      setPercent(event.percent);
      setMessage(event.message);
    });
    try {
      // Devuelve `false` si se cancela el destino o el render: se cierra igual.
      if (target.kind === "song") await exportReferencePackage(target.regionId, includeClick);
      else await exportReferenceSession(includeClick);
      close();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
      setRunning(false);
    } finally {
      unlisten();
    }
  };

  const title =
    target.kind === "song"
      ? t("reference.exportSongTitle", { name: target.regionName })
      : t("reference.exportSessionTitle");

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={title}>
        <h2>{title}</h2>
        <p>{t("reference.explanation")}</p>
        <label className="lt-cue-field">
          <span>
            <input
              type="checkbox"
              checked={includeClick}
              disabled={running}
              onChange={(event) => setIncludeClick(event.target.checked)}
            />{" "}
            {t("reference.includeClick")}
          </span>
        </label>
        {running ? (
          <div role="status" aria-live="polite">
            <progress max={100} value={percent} aria-label={t("reference.progress")} />
            <div>{message}</div>
          </div>
        ) : null}
        {error ? <p role="alert">{error}</p> : null}
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={dismiss}>
            {running ? t("reference.cancelExport") : t("reference.close")}
          </button>
          {!running ? (
            <button type="button" onClick={() => void start()}>
              {t("reference.export")}
            </button>
          ) : null}
        </div>
      </div>
    </div>
  );
}
