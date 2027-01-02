import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import type { CustomVoiceCue } from "@libretracks/shared/models";

import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import { isMobileApp, previewCustomVoiceCue } from "../desktopApi";
import { useDismissOnBack } from "../mobile/backNavigation";
import { addCustomCues, removeCustomCue, renameCustomCue, reportCueError } from "./customCueFiles";
import { useCustomCuesStore } from "./customCuesStore";
import {
  recentCustomCueNames,
  rememberCustomCue,
  useCustomCueWindowStore,
} from "./customCueWindowStore";

/** Con tan pocos se ven todos de un vistazo: los recientes solo repetirían. */
const RECENTS_FROM = 6;

const searchable = (text: string) =>
  text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

/** Escuchar uno cada vez; se para al cerrar la ventana. */
function useCuePreview() {
  const [playing, setPlaying] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const active = useRef<string | null>(null);

  const stop = useCallback(() => {
    window.clearTimeout(timer.current);
    if (active.current === null) return;
    active.current = null;
    setPlaying(null);
    void previewCustomVoiceCue(null).catch(() => undefined);
  }, []);

  const toggle = useCallback(
    async (name: string) => {
      if (active.current === name) {
        stop();
        return;
      }
      window.clearTimeout(timer.current);
      active.current = name;
      setPlaying(name);
      const finished = () => {
        if (active.current !== name) return;
        active.current = null;
        setPlaying(null);
      };
      try {
        const seconds = await previewCustomVoiceCue(name);
        // Otro (o ninguno) desde que se pidió: este temporizador ya no manda.
        if (active.current === name) timer.current = window.setTimeout(finished, seconds * 1000);
      } catch (error) {
        finished();
        await reportCueError(error);
      }
    },
    [stop],
  );

  useEffect(() => stop, [stop]);
  return { playing, toggle };
}

function CustomCuesWindow() {
  const { t } = useTranslation();
  const { isGuest } = useNetworkPermissions();
  const pick = useCustomCueWindowStore((state) => state.pick);
  const close = useCustomCueWindowStore((state) => state.close);
  const cues = useCustomCuesStore((state) => state.cues);
  const refresh = useCustomCuesStore((state) => state.refresh);
  const openFolder = useCustomCuesStore((state) => state.openFolder);
  const [query, setQuery] = useState("");
  const [recentNames] = useState(recentCustomCueNames);
  const { playing, toggle } = useCuePreview();

  useDismissOnBack(close, true);
  useEffect(() => {
    void refresh();
    // Volver del explorador de archivos con un WAV nuevo en la carpeta.
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh]);

  const needle = searchable(query.trim());
  const found = useMemo(
    () => (needle ? cues.filter((cue) => searchable(cue.label).includes(needle)) : cues),
    [cues, needle],
  );
  const recents = useMemo(() => {
    if (!pick || needle || cues.length < RECENTS_FROM) return [];
    return recentNames.flatMap((name) => cues.find((cue) => cue.name === name) ?? []);
  }, [cues, needle, pick, recentNames]);

  const choose = (cue: CustomVoiceCue) => {
    rememberCustomCue(cue.name);
    close();
    pick?.onPick(cue);
  };

  const row = (cue: CustomVoiceCue) => (
    <li key={cue.name} className={pick?.current === cue.name ? "is-current" : undefined}>
      {/* Los archivos de un invitado están en el anfitrión: aquí no hay nada
          que escuchar, renombrar ni borrar. */}
      {isGuest ? null : (
        <button
          type="button"
          className="lt-custom-cues-icon"
          aria-label={t(playing === cue.name ? "transport.customCues.stop" : "transport.customCues.listen", {
            name: cue.label,
          })}
          onClick={() => void toggle(cue.name)}
        >
          <span className="material-symbols-outlined" aria-hidden="true">
            {playing === cue.name ? "stop" : "volume_up"}
          </span>
        </button>
      )}
      {pick ? (
        <button
          type="button"
          className="lt-custom-cues-name"
          aria-current={pick.current === cue.name || undefined}
          onClick={() => choose(cue)}
        >
          {cue.label}
        </button>
      ) : (
        <span className="lt-custom-cues-name">{cue.label}</span>
      )}
      {cue.removable && !isGuest && !pick ? (
        <>
          <button
            type="button"
            className="lt-custom-cues-icon"
            aria-label={t("transport.customCues.rename", { name: cue.label })}
            onClick={() => void renameCustomCue(cue)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">edit</span>
          </button>
          <button
            type="button"
            className="lt-custom-cues-icon"
            aria-label={t("transport.customCues.delete", { name: cue.label })}
            onClick={() => void removeCustomCue(cue)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">delete</span>
          </button>
        </>
      ) : null}
    </li>
  );

  return createPortal(
    <div className="lt-modal-backdrop" onClick={close}>
      <section
        className="lt-settings-modal lt-custom-cues-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="lt-custom-cues-title"
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === "Escape") close();
        }}
      >
        <header className="lt-settings-modal-header">
          <h2 id="lt-custom-cues-title">
            {t(pick ? "transport.customCues.pickTitle" : "transport.customCues.group")}
          </h2>
          <button
            type="button"
            className="lt-settings-modal-close"
            aria-label={t("common.close")}
            onClick={close}
          >
            <span className="material-symbols-outlined" aria-hidden="true">close</span>
          </button>
        </header>
        <div className="lt-custom-cues-bar">
          <input
            type="search"
            className="lt-pad-manager-name-input"
            value={query}
            placeholder={t("transport.customCues.search")}
            aria-label={t("transport.customCues.search")}
            // En táctil el teclado taparía la lista nada más abrir.
            autoFocus={!isMobileApp}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && pick && needle && found.length === 1) choose(found[0]);
            }}
          />
          {isGuest ? null : (
            <button type="button" className="lt-pads-manage-btn" onClick={() => void addCustomCues()}>
              {t("transport.customCues.addAudio")}
            </button>
          )}
        </div>
        <div className="lt-custom-cues-scroll">
          {recents.length > 0 ? (
            <>
              <h3>{t("transport.customCues.recent")}</h3>
              <ul aria-label={t("transport.customCues.recent")}>{recents.map(row)}</ul>
              <h3>{t("transport.customCues.all")}</h3>
            </>
          ) : null}
          {found.length > 0 ? (
            <ul aria-label={t("transport.customCues.all")}>{found.map(row)}</ul>
          ) : (
            <p className="lt-pad-manager-empty">
              {t(needle ? "transport.customCues.noMatch" : "transport.customCues.empty")}
            </p>
          )}
        </div>
        {isMobileApp || isGuest || pick ? null : (
          <footer className="lt-custom-cues-footer">
            <span>{t("transport.customCues.hint")}</span>
            <button type="button" className="lt-pads-manage-btn" onClick={() => void openFolder()}>
              {t("transport.customCues.openFolder")}
            </button>
          </footer>
        )}
      </section>
    </div>,
    document.body,
  );
}

/** Montado siempre; la ventana solo existe (con su búsqueda) mientras se ve. */
export function CustomCuesModal() {
  return useCustomCueWindowStore((state) => state.open) ? <CustomCuesWindow /> : null;
}
