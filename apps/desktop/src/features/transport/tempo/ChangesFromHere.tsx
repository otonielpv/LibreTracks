import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  getEffectiveBpmAt,
  regionTransposeAt,
  transposeKey,
  type SongView,
} from "@libretracks/shared/models";

import { PopoverShell } from "../panels/PopoverShell";
import { formatClock } from "../helpers";
import { formatSemitones } from "../menus/tempoLaneMenus";
import { formatTempoBpm, TEMPO_MAX_BPM, TEMPO_MIN_BPM } from "./tempoEnvelope";

export type ChangesFromHereActions = {
  apply: (changes: { bpm?: number | null; semitones?: number | null }) => Promise<void> | void;
  deletePitchChange: (changeId: string) => Promise<void> | void;
};

type Props = {
  song: SongView | null;
  /** Posición del cabezal (segundos de vista) al abrir el panel. */
  getCursorSeconds: () => number;
  actions: ChangesFromHereActions;
  disabled?: boolean;
};

const SEMITONE_OPTIONS = Array.from({ length: 25 }, (_, index) => index - 12);

/**
 * «Desde aquí»: cambiar el tempo y/o el tono que SUENAN desde el cabezal, en
 * cualquier punto de una canción y en cualquier vista (la barra superior está
 * en todas). Es una opción aparte: el BPM de la barra y la transposición de
 * la canción siguen funcionando como siempre.
 *
 * - Tempo: un punto de velocidad (el audio acelera o frena desde ahí, sin
 *   cambiar el tono). Se ve y se ajusta en el carril de tempo.
 * - Tono: un cambio de tono (el audio sube o baja desde ahí, sin cambiar la
 *   velocidad). La lista de abajo enseña los de la canción y deja quitarlos.
 */
export function ChangesFromHere({ song, getCursorSeconds, actions, disabled }: Props) {
  const { t } = useTranslation();
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const [open, setOpen] = useState(false);
  const [at, setAt] = useState(0);
  const [bpmDraft, setBpmDraft] = useState("");
  const [semitones, setSemitones] = useState(0);

  const region = useMemo(
    () =>
      (song?.regions ?? []).find(
        (candidate) => at >= candidate.startSeconds && at < candidate.endSeconds,
      ) ?? null,
    [song, at],
  );
  const pitchChanges = useMemo(
    () => [...(region?.pitchChanges ?? [])].sort((a, b) => a.startSeconds - b.startSeconds),
    [region],
  );

  const openPanel = () => {
    const cursor = getCursorSeconds();
    setAt(cursor);
    const here = (song?.regions ?? []).find(
      (candidate) => cursor >= candidate.startSeconds && cursor < candidate.endSeconds,
    );
    setBpmDraft(song ? formatTempoBpm(getEffectiveBpmAt(song, cursor)) : "");
    setSemitones(here ? regionTransposeAt(here, cursor) : 0);
    setOpen(true);
  };

  const parsedBpm = Number(bpmDraft.replace(",", "."));
  const bpmValid =
    Number.isFinite(parsedBpm) && parsedBpm >= TEMPO_MIN_BPM && parsedBpm <= TEMPO_MAX_BPM;
  const resultingKey = region ? transposeKey(region.key, semitones) : null;

  const run = async (changes: { bpm?: number | null; semitones?: number | null }) => {
    await actions.apply(changes);
    setOpen(false);
  };

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        className="lt-tap-tempo-button lt-changes-from-here-button"
        aria-label={t("transport.changesFromHere.buttonAria")}
        title={t("transport.changesFromHere.buttonAria")}
        disabled={disabled || !song}
        onClick={() => (open ? setOpen(false) : openPanel())}
      >
        <span className="material-symbols-outlined" aria-hidden="true">
          tune
        </span>
        <span>{t("transport.changesFromHere.button")}</span>
      </button>
      <PopoverShell
        open={open}
        anchorRef={buttonRef}
        ariaLabel={t("transport.changesFromHere.title")}
        onClose={() => setOpen(false)}
      >
        <header className="lt-pads-popover-header">
          <span className="material-symbols-outlined" aria-hidden="true">
            tune
          </span>
          <h3>{t("transport.changesFromHere.title", { time: formatClock(at) })}</h3>
        </header>
        {!region ? (
          <p className="lt-changes-from-here-hint">{t("transport.changesFromHere.outsideSong")}</p>
        ) : (
          <div className="lt-pads-controls">
            <p className="lt-changes-from-here-hint">
              {t("transport.changesFromHere.hint", { song: region.name })}
            </p>

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">{t("transport.changesFromHere.tempo")}</span>
              <input
                className="lt-pads-select"
                aria-label={t("transport.changesFromHere.tempo")}
                type="text"
                inputMode="decimal"
                value={bpmDraft}
                onChange={(event) => setBpmDraft(event.target.value.replace(/[^\d.,]/g, ""))}
              />
              <button
                type="button"
                className="lt-pads-manage-btn"
                disabled={!bpmValid}
                onClick={() => void run({ bpm: parsedBpm })}
              >
                {t("transport.changesFromHere.applyTempo")}
              </button>
            </div>

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">{t("transport.changesFromHere.pitch")}</span>
              <select
                className="lt-pads-select"
                aria-label={t("transport.changesFromHere.pitch")}
                value={semitones}
                onChange={(event) => setSemitones(Number(event.target.value))}
              >
                {SEMITONE_OPTIONS.map((value) => (
                  <option key={value} value={value}>
                    {formatSemitones(value)}
                    {region.key ? ` (${transposeKey(region.key, value)})` : ""}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className="lt-pads-manage-btn"
                onClick={() => void run({ semitones })}
              >
                {t("transport.changesFromHere.applyPitch")}
              </button>
            </div>
            {resultingKey ? (
              <p className="lt-changes-from-here-hint">
                {t("transport.changesFromHere.resultingKey", { key: resultingKey })}
              </p>
            ) : null}

            <button
              type="button"
              className="lt-pads-manage-btn"
              disabled={!bpmValid}
              onClick={() => void run({ bpm: parsedBpm, semitones })}
            >
              {t("transport.changesFromHere.applyBoth")}
            </button>

            {pitchChanges.length > 0 ? (
              <div className="lt-changes-from-here-list">
                <span className="lt-pads-field-label">{t("transport.changesFromHere.pitchList")}</span>
                {pitchChanges.map((change) => (
                  <div key={change.id} className="lt-changes-from-here-item">
                    <span>
                      {formatClock(change.startSeconds)} · {formatSemitones(change.semitones)}
                      {region.key ? ` (${transposeKey(region.key, change.semitones)})` : ""}
                    </span>
                    <button
                      type="button"
                      className="lt-pads-manage-btn"
                      aria-label={t("transport.changesFromHere.deletePitch")}
                      title={t("transport.changesFromHere.deletePitch")}
                      onClick={() => void actions.deletePitchChange(change.id)}
                    >
                      ✕
                    </button>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        )}
      </PopoverShell>
    </>
  );
}
