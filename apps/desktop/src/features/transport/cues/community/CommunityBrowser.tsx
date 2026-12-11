import { useEffect } from "react";
import { useTranslation } from "react-i18next";

import { useDismissOnBack } from "../../mobile/backNavigation";
import type { CommunityPackInfo } from "../../desktopApi";
import { parseCommunityError, type CommunityHandlers } from "./communityHandlers";
import { useCommunityStore } from "./communityStore";
import "./community.css";

/** Texto traducido de un error `community:<codigo>:<mensaje>`. */
export function useCommunityErrorText() {
  const { t } = useTranslation();
  const error = useCommunityStore((state) => state.error);
  if (!error) return null;
  return t(`community.errors.${error.code}`, { defaultValue: t("community.errors.server_error") });
}

export { parseCommunityError };

/**
 * «Explorar» la biblioteca comunitaria. La banda de aviso es fija y no se puede
 * ocultar (D9d); el aviso previo sale solo la primera vez.
 */
export function CommunityBrowser({ handlers }: { handlers: CommunityHandlers }) {
  const { t } = useTranslation();
  const state = useCommunityStore();
  const errorText = useCommunityErrorText();
  const close = () => state.set({ browserOpen: false, detail: null, error: null, message: null });
  useDismissOnBack(close, state.browserOpen);

  useEffect(() => {
    if (!state.browserOpen || !state.noticeAccepted) return;
    void handlers.search(0);
    void handlers.loadUploads();
    // Solo al abrir: buscar de nuevo es una acción explícita.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.browserOpen, state.noticeAccepted]);

  if (!state.browserOpen) return null;

  if (!state.noticeAccepted) {
    return (
      <div className="lt-cue-assign-backdrop" role="presentation">
        <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={t("community.firstTimeTitle")}>
          <h2>{t("community.firstTimeTitle")}</h2>
          <p>{t("community.firstTimeBody")}</p>
          <div className="lt-cue-assign-actions">
            <button type="button" onClick={close}>{t("community.cancel")}</button>
            <button type="button" className="is-primary" onClick={() => state.acceptNotice()}>
              {t("community.firstTimeAccept")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  const detail = state.detail;
  const row = (info: CommunityPackInfo) => (
    <li key={info.id} className="lt-community-row">
      <button type="button" className="lt-community-row-main" onClick={() => void handlers.openDetail(info)}>
        <strong>{info.name}</strong>
        <span>{t("community.byAuthor", { author: info.author })}</span>
        <span>{t("community.counts", { cues: info.cueCount, rules: info.ruleCount })}</span>
        {info.tags.length > 0 ? <span>{info.tags.join(", ")}</span> : null}
      </button>
    </li>
  );

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign lt-community" role="dialog" aria-modal="true" aria-label={t("community.title")}>
        <h2>{t("community.title")}</h2>
        <p className="lt-community-warning" role="note">{t("community.warning")}</p>
        {errorText ? <p role="alert">{errorText}</p> : null}
        {state.message ? <p role="status">{state.message}</p> : null}

        {detail ? (
          <section aria-label={detail.info.name}>
            <h3>{detail.info.name}</h3>
            <p>{detail.info.description || t("community.noDescription")}</p>
            <p>
              {t("community.byAuthor", { author: detail.info.author })} · {t("community.license", { license: detail.info.license })}
            </p>
            {detail.loading ? <p>{t("community.loading")}</p> : null}
            {detail.data ? (
              <>
                <p>
                  {t("community.contents", {
                    cues: detail.data.summary.cueCount,
                    rules: detail.data.summary.ruleCount,
                    midi: detail.data.summary.midiCues,
                    automation: detail.data.summary.automationCues,
                  })}
                </p>
                {detail.data.summary.actionTypes.length > 0 ? (
                  <p>{t("community.actions", { actions: detail.data.summary.actionTypes.join(", ") })}</p>
                ) : null}
                <p>{t("community.reviewBeforeUse")}</p>
              </>
            ) : null}
            <div className="lt-cue-assign-actions">
              <button type="button" onClick={() => state.set({ detail: null, error: null, message: null })}>
                {t("community.back")}
              </button>
              <button
                type="button"
                disabled={state.reported.includes(detail.info.id)}
                onClick={() => void handlers.report(detail.info)}
              >
                {state.reported.includes(detail.info.id) ? t("community.reportedDone") : t("community.report")}
              </button>
              <button
                type="button"
                className="is-primary"
                disabled={!detail.data}
                onClick={() => void handlers.install(detail.info)}
              >
                {t("community.install")}
              </button>
            </div>
          </section>
        ) : (
          <>
            <div className="lt-community-search">
              <input
                type="search"
                value={state.query}
                placeholder={t("community.search")}
                aria-label={t("community.search")}
                onChange={(event) => state.set({ query: event.target.value })}
                onKeyDown={(event) => event.key === "Enter" && void handlers.search(0)}
              />
              <input
                type="text"
                value={state.tag}
                placeholder={t("community.tag")}
                aria-label={t("community.tag")}
                onChange={(event) => state.set({ tag: event.target.value })}
                onKeyDown={(event) => event.key === "Enter" && void handlers.search(0)}
              />
              <button type="button" onClick={() => void handlers.search(0)}>{t("community.searchButton")}</button>
            </div>
            {state.loading && state.packs.length === 0 ? <p>{t("community.loading")}</p> : null}
            {!state.loading && !state.error && state.packs.length === 0 ? <p>{t("community.empty")}</p> : null}
            <ul className="lt-community-list">{state.packs.map(row)}</ul>
            {state.hasMore ? (
              <button type="button" onClick={() => void handlers.search(state.page + 1)}>{t("community.more")}</button>
            ) : null}
            {state.uploads.length > 0 ? (
              <section aria-label={t("community.myUploads")}>
                <h3>{t("community.myUploads")}</h3>
                <ul className="lt-community-list">
                  {state.uploads.map((upload) => (
                    <li key={upload.remoteId}>
                      {upload.name}: {t(`community.status.${upload.status}`)}
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
            <div className="lt-cue-assign-actions">
              <button type="button" onClick={close}>{t("community.close")}</button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
