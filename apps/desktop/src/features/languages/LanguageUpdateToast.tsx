import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { languageDisplayName } from "@libretracks/shared/i18n/locales";

import { isTransportQuiet } from "../storeReview/storeReview";
import { formatStorageError, formatUserFacingError } from "../transport/errors/formatTransportError";
import { useTransportStore } from "../transport/store";
import { useLanguagesStore } from "./languagesStore";
import {
  checkLanguageUpdates,
  installLanguageUpdates,
  languageUpdates,
  snoozeLanguageUpdates,
} from "./languageUpdates";
import "./languages.css";

/** Lets the session open first. */
export const CHECK_DELAY_MS = 10_000;

/**
 * «Hay novedades: ucraniano (Voz guía) — Actualizar». Never over a song that
 * is playing: it waits for the transport to stop.
 */
export function LanguageUpdateToast({ enabled }: { enabled: boolean }) {
  const { t } = useTranslation();
  const { catalog, updateNotice, busy, error } = useLanguagesStore();
  const quiet = useTransportStore((state) => isTransportQuiet(state.playback));
  const [updating, setUpdating] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    const timer = window.setTimeout(() => void checkLanguageUpdates(), CHECK_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [enabled]);

  const updates = languageUpdates(catalog);
  if (!updateNotice || (!updating && (!quiet || updates.length === 0))) return null;

  const install = async () => {
    setUpdating(true);
    setFailed(false);
    setFailed(!(await installLanguageUpdates()));
    setUpdating(false);
  };
  const list = updates
    .map(({ code, kind }) => `${languageDisplayName(code)} (${t(`languages.${kind}`)})`)
    .join(", ");

  return (
    <div className="lt-language-update-toast" role="status">
      <span className="material-symbols-outlined" aria-hidden="true">
        translate
      </span>
      <span className="lt-language-update-toast-text">
        {failed && error
          ? formatStorageError(String(error), t) ?? formatUserFacingError(error, t)
          : t("languages.updateNotice", { list })}
      </span>
      {updating ? (
        <span>{busy?.percent ?? 0}%</span>
      ) : (
        <>
          <button
            type="button"
            className="lt-link-button"
            disabled={busy !== null}
            onClick={() => void install()}
          >
            {t(failed ? "languages.retry" : "languages.update")}
          </button>
          <button type="button" className="lt-link-button" onClick={() => snoozeLanguageUpdates()}>
            {t("languages.later")}
          </button>
        </>
      )}
    </div>
  );
}
