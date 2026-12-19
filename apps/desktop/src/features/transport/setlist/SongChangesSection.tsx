import { memo, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { transposeKey, type SongRegionSummary, type SongView } from "@libretracks/shared/models";

import { formatMusicalPosition } from "../helpers";
import type { TimelineMenus } from "../menus/timelineMenus";
import { clampSemitones, formatSemitoneLabel, pitchEnvelopePoints } from "../tempo/pitchEnvelope";
import { parseBpmDraft } from "../tempo/tempoFieldInput";
import { formatTempoBpm, tempoEnvelopePoints, type TempoEnvelopePoint } from "../tempo/tempoEnvelope";
import { laneRampIsOn } from "../tempo/tempoLaneRamp";

type Props = {
  song: SongView;
  region: SongRegionSummary;
  menus: Pick<
    TimelineMenus,
    | "openMenu"
    | "tempoLaneSetBpm"
    | "tempoLanePointMenu"
    | "addTempoChangeItems"
    | "pitchLaneSetSemitones"
    | "pitchLanePointMenu"
    | "addPitchChangeItems"
  >;
};

/** El BPM de un punto, escrito: se aplica con Intro o al salir del campo. */
function BpmInput({ point, onCommit }: { point: TempoEnvelopePoint; onCommit: (bpm: number) => void }) {
  const { t } = useTranslation();
  const shown = formatTempoBpm(point.bpm);
  const [draft, setDraft] = useState(shown);
  useEffect(() => setDraft(shown), [shown]);
  const commit = () => {
    const bpm = parseBpmDraft(draft);
    if (bpm === null || Math.abs(bpm - point.bpm) < 0.005) return setDraft(shown);
    onCommit(bpm);
  };
  return (
    <input
      className="lt-setlist-settings-input lt-song-changes-bpm"
      inputMode="decimal"
      value={draft}
      aria-label={t("setlistView.changes.bpmAria")}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => event.key === "Enter" && commit()}
    />
  );
}

/**
 * Edit → Canción: los cambios de tempo y de tono de la canción como lista,
 * para editarlos con el dedo o escribiendo (en el teléfono no hay carriles).
 * Son los mismos puntos que los carriles de tempo y de tono, y cada acción la
 * de sus menús (tempoLaneMenus): un paso de deshacer cada una. Los cambios
 * nuevos van al principio de una sección o a un compás escrito, no al cursor:
 * en esta vista no se ve ni se mueve.
 */
function SongChangesSectionComponent({ song, region, menus }: Props) {
  const { t } = useTranslation();
  const headingId = useId();
  const tempoPoints = tempoEnvelopePoints(song).filter((point) => point.regionId === region.id);
  // El tono al arrancar la canción ya tiene su control (Transposición, arriba).
  const pitchPoints = pitchEnvelopePoints(song).filter(
    (point) => point.regionId === region.id && point.kind === "change",
  );
  const position = (seconds: number) => formatMusicalPosition(seconds, song);

  return (
    <section className="lt-setlist-settings-section" aria-labelledby={headingId}>
      <h3 id={headingId} className="lt-setlist-settings-heading">
        <span className="material-symbols-outlined" aria-hidden="true">timeline</span>
        {t("setlistView.changes.section")}
      </h3>

      <h4 className="lt-song-changes-subheading">{t("setlistView.changes.tempo")}</h4>
      <ul className="lt-song-changes-list">
        {tempoPoints.map((point) => (
          <li key={point.key} className="lt-song-changes-row" data-tempo-point={point.key}>
            <span className="lt-song-changes-position">{position(point.seconds)}</span>
            <BpmInput point={point} onCommit={(bpm) => void menus.tempoLaneSetBpm(point, bpm)} />
            <span className="lt-setlist-settings-unit">BPM{laneRampIsOn(point) ? " ↗" : ""}</span>
            <button
              type="button"
              className="lt-setlist-settings-button"
              aria-label={t("setlistView.changes.more")}
              title={t("setlistView.changes.more")}
              onClick={(event) =>
                menus.openMenu(event, `${position(point.seconds)} · ${formatTempoBpm(point.bpm)} BPM`, menus.tempoLanePointMenu(point))
              }
            >
              <span className="material-symbols-outlined" aria-hidden="true">more_horiz</span>
            </button>
          </li>
        ))}
      </ul>
      <div className="lt-setlist-settings-row">
        <button
          type="button"
          className="lt-setlist-settings-button"
          aria-haspopup="menu"
          onClick={(event) => menus.openMenu(event, t("setlistView.changes.addTempo"), menus.addTempoChangeItems(region.id))}
        >
          <span className="material-symbols-outlined" aria-hidden="true">add</span>
          {t("setlistView.changes.addTempo")}
        </button>
      </div>

      <h4 className="lt-song-changes-subheading">{t("setlistView.changes.pitch")}</h4>
      <ul className="lt-song-changes-list">
        {pitchPoints.map((point) => {
          const sounding = transposeKey(point.regionKey, point.semitones);
          return (
            <li key={point.key} className="lt-song-changes-row" data-pitch-point={point.key}>
              <span className="lt-song-changes-position">{position(point.seconds)}</span>
              <button
                type="button"
                className="lt-setlist-settings-button"
                aria-label={t("setlistView.changes.down")}
                disabled={point.semitones <= -12}
                onClick={() => void menus.pitchLaneSetSemitones(point, clampSemitones(point.semitones - 1))}
              >
                −
              </button>
              <output className="lt-setlist-settings-value">
                {formatSemitoneLabel(point.semitones)}
                {sounding ? ` (${sounding})` : ""}
              </output>
              <button
                type="button"
                className="lt-setlist-settings-button"
                aria-label={t("setlistView.changes.up")}
                disabled={point.semitones >= 12}
                onClick={() => void menus.pitchLaneSetSemitones(point, clampSemitones(point.semitones + 1))}
              >
                +
              </button>
              <button
                type="button"
                className="lt-setlist-settings-button"
                aria-label={t("setlistView.changes.more")}
                title={t("setlistView.changes.more")}
                onClick={(event) =>
                  menus.openMenu(event, `${position(point.seconds)} · ${formatSemitoneLabel(point.semitones)}`, menus.pitchLanePointMenu(point))
                }
              >
                <span className="material-symbols-outlined" aria-hidden="true">more_horiz</span>
              </button>
            </li>
          );
        })}
      </ul>
      <div className="lt-setlist-settings-row">
        <button
          type="button"
          className="lt-setlist-settings-button"
          aria-haspopup="menu"
          onClick={(event) => menus.openMenu(event, t("setlistView.changes.addPitch"), menus.addPitchChangeItems(region.id))}
        >
          <span className="material-symbols-outlined" aria-hidden="true">add</span>
          {t("setlistView.changes.addPitch")}
        </button>
      </div>
    </section>
  );
}

export const SongChangesSection = memo(SongChangesSectionComponent);
