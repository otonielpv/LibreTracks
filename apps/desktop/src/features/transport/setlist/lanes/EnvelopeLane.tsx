import { memo, useLayoutEffect, useRef, type CSSProperties, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import type { SongRegionSummary, SongView } from "@libretracks/shared/models";

import type { TimelineMenus } from "../../menus/timelineMenus";
import { drawPitchLane } from "../../Renderer/drawPitchLane";
import { drawTempoLane } from "../../Renderer/drawTempoLane";
import { PitchLaneOverlay, type PitchLaneActions } from "../../tempo/PitchLaneOverlay";
import { TempoLaneOverlay, type TempoLaneActions } from "../../tempo/TempoLaneOverlay";
import { useTimelineUIStore } from "../../uiStore";
import type { SongTimeScale } from "../songTimeScale";
import { songMeterChanges } from "./TempoLane";

export const ENVELOPE_LANE_HEIGHT = 72;

type EnvelopeLaneProps = {
  song: SongView;
  scale: SongTimeScale;
  onSeek: (seconds: number) => void;
} & (
  | {
      kind: "tempo";
      actions: TempoLaneActions;
      /** La canción y los menús de sus cambios de compás (los de la DAW). */
      region: SongRegionSummary;
      menus: Pick<TimelineMenus, "openMenu" | "timeSignatureMarkerContextMenu">;
    }
  | { kind: "pitch"; actions: PitchLaneActions }
);

/**
 * Edit → Lanes: las pistas de tempo y de tono de la DAW, las mismas. El
 * dibujo es el del canvas de la DAW (Renderer/drawTempoLane, drawPitchLane) y
 * la interacción su misma capa (TempoLaneOverlay, PitchLaneOverlay), puestos
 * sobre la escala de tiempo de esta vista: arrastrar un punto, doble clic para
 * añadir uno y clic derecho para su menú hacen aquí lo mismo que allí.
 *
 * El de tempo es EL carril de tempo de esta vista (siempre está, sin cerrar):
 * sobre los cambios de compás que pinta el canvas lleva botones con su menú.
 */
function EnvelopeLaneComponent(props: EnvelopeLaneProps) {
  const { song, scale, onSeek, kind } = props;
  const { t } = useTranslation();
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  // La «cámara» de la DAW equivalente a esta escala: x = s · pps − cámara.
  const cameraX = scale.startSeconds * scale.pxPerSecond + scale.scrollPx;
  const scaleRef = useRef({ cameraX, pxPerSecond: scale.pxPerSecond });
  scaleRef.current = { cameraX, pxPerSecond: scale.pxPerSecond };
  const lane = kind === "tempo" ? "tempoLane" : "pitchLane";

  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    const ratio = window.devicePixelRatio || 1;
    const width = Math.max(0, Math.round(scale.widthPx));
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(ENVELOPE_LANE_HEIGHT * ratio);
    canvas.style.width = `${width}px`;
    canvas.style.height = `${ENVELOPE_LANE_HEIGHT}px`;
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, ENVELOPE_LANE_HEIGHT);
    const view = { song, cameraX, zoomLevel: scale.pxPerSecond, width };
    if (kind === "tempo") drawTempoLane(context, view, 0, ENVELOPE_LANE_HEIGHT);
    else drawPitchLane(context, view, 0, ENVELOPE_LANE_HEIGHT);
  }, [cameraX, kind, scale.pxPerSecond, scale.widthPx, song]);

  const seekAt = (event: ReactMouseEvent<HTMLDivElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    const zoomFactor = rect.width > 0 ? event.currentTarget.offsetWidth / rect.width : 1;
    onSeek(scale.clampSeconds(scale.pxToSeconds((event.clientX - rect.left) * (zoomFactor || 1))));
  };
  const overlayProps = {
    song,
    laneHeight: ENVELOPE_LANE_HEIGHT,
    getCameraX: () => scaleRef.current.cameraX,
    getPixelsPerSecond: () => scaleRef.current.pxPerSecond,
    onEmptyMouseDown: seekAt,
  };

  return (
    <div
      className={`lt-setlist-lane-row is-envelope is-${kind}-envelope${kind === "tempo" ? " is-tempo" : ""}`}
      style={{ height: `${ENVELOPE_LANE_HEIGHT}px` } as CSSProperties}
      data-lane-kind={`${kind}-envelope`}
    >
      <div className="lt-setlist-lane-header">
        <span className="material-symbols-outlined lt-setlist-lane-kind-icon" aria-hidden="true">
          {kind === "tempo" ? "speed" : "music_note"}
        </span>
        <strong className="lt-setlist-lane-name">{t(`transport.${lane}.trackName`)}</strong>
        {kind === "pitch" ? (
          <button
            type="button"
            className="lt-setlist-lane-toggle"
            aria-label={t(`transport.${lane}.hide`)}
            title={t(`transport.${lane}.hide`)}
            onClick={() => useTimelineUIStore.getState().setPitchLaneVisible(false)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">close</span>
          </button>
        ) : null}
      </div>
      <div className="lt-setlist-lane-cell lt-setlist-envelope-cell">
        <canvas ref={canvasRef} className="lt-setlist-envelope-canvas" aria-hidden="true" />
        {props.kind === "tempo" ? (
          <>
            <TempoLaneOverlay {...overlayProps} actions={props.actions} />
            {songMeterChanges(song, props.region).map((marker) => {
              const x = scale.secondsToPx(marker.startSeconds);
              if (x < -40 || x > scale.widthPx + 10) return null;
              const open = (event: ReactMouseEvent<HTMLElement>) => {
                event.preventDefault();
                event.stopPropagation();
                props.menus.openMenu(event, marker.signature, props.menus.timeSignatureMarkerContextMenu(marker));
              };
              return (
                <button
                  key={marker.id}
                  type="button"
                  className="lt-setlist-envelope-meter"
                  data-meter-marker-id={marker.id}
                  style={{ left: `${x}px` }}
                  aria-label={t("setlistView.tempo.meterAria", { signature: marker.signature })}
                  title={t("setlistView.tempo.meterAria", { signature: marker.signature })}
                  onPointerDown={(event) => event.stopPropagation()}
                  onClick={open}
                  onContextMenu={open}
                />
              );
            })}
          </>
        ) : (
          <PitchLaneOverlay {...overlayProps} actions={props.actions} />
        )}
      </div>
    </div>
  );
}

export const EnvelopeLane = memo(EnvelopeLaneComponent);
