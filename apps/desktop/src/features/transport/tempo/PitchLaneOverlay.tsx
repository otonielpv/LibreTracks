import { useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { transposeKey, type SongView } from "@libretracks/shared/models";

import { screenXToSeconds, secondsToScreenX } from "../timeline/timelineMath";
import {
  formatSemitoneLabel,
  hitPitchEnvelopePoint,
  laneYToSemitones,
  pitchEnvelopeAt,
  pitchEnvelopePoints,
  pitchPointMoveBounds,
  semitonesToLaneY,
  type PitchEnvelopePoint,
} from "./pitchEnvelope";
import { dragGhostClass, laneDragScale } from "./laneDrag";
import { snapLaneSeconds } from "./laneSnap";

/** Lo que el carril de tono pide al resto de la app (ver tempoLaneMenus). */
export type PitchLaneActions = {
  setPointSemitones: (point: PitchEnvelopePoint, semitones: number) => Promise<void> | void;
  movePoint: (point: PitchEnvelopePoint, seconds: number, semitones: number | null) => Promise<void> | void;
  insertPoint: (seconds: number, semitones: number) => Promise<void> | void;
  openPointMenu: (event: ReactMouseEvent, point: PitchEnvelopePoint) => void;
  openLaneMenu: (event: ReactMouseEvent, seconds: number) => void;
};

type Props = {
  song: SongView;
  laneHeight: number;
  getCameraX: () => number;
  getPixelsPerSecond: () => number;
  actions: PitchLaneActions;
  onEmptyMouseDown: (event: ReactMouseEvent<HTMLDivElement>) => void;
};

type Drag = {
  point: PitchEnvelopePoint;
  pointerId: number;
  pointerType: string;
  startClientX: number;
  startClientY: number;
  startY: number;
  moved: boolean;
  seconds: number;
  semitones: number;
};

const DRAG_THRESHOLD_PX = 3;

/**
 * La capa que recibe el puntero sobre el carril de tono (el canvas pinta los
 * escalones en Renderer/drawPitchLane):
 * - arrastrar un punto arriba/abajo cambia los semitonos desde ahí (de uno en
 *   uno); a los lados lo mueve (los arranques de canción no se mueven);
 * - doble clic añade un cambio de tono en ese instante, a esa altura;
 * - clic derecho: el menú del punto o del carril.
 */
export function PitchLaneOverlay({ song, laneHeight, getCameraX, getPixelsPerSecond, actions, onEmptyMouseDown }: Props) {
  const { t } = useTranslation();
  const [drag, setDrag] = useState<Drag | null>(null);
  const dragRef = useRef<Drag | null>(null);
  const points = pitchEnvelopePoints(song);

  const localXY = (element: HTMLElement, clientX: number, clientY: number) => {
    const rect = element.getBoundingClientRect();
    const scaleX = rect.width > 0 ? element.offsetWidth / rect.width : 1;
    const scaleY = rect.height > 0 ? element.offsetHeight / rect.height : 1;
    return { x: (clientX - rect.left) * (scaleX || 1), y: (clientY - rect.top) * (scaleY || 1) };
  };
  const secondsAtX = (x: number) => screenXToSeconds(x, getCameraX(), getPixelsPerSecond());
  const xOfSeconds = (seconds: number) => secondsToScreenX(seconds, getCameraX(), getPixelsPerSecond());

  const finish = async (current: Drag) => {
    if (!current.moved) return;
    const { point } = current;
    const semitonesChanged = current.semitones !== point.semitones;
    const secondsChanged = point.kind === "change" && Math.abs(current.seconds - point.seconds) >= 1e-3;
    if (secondsChanged) {
      await actions.movePoint(point, current.seconds, semitonesChanged ? current.semitones : null);
    } else if (semitonesChanged) {
      await actions.setPointSemitones(point, current.semitones);
    }
  };

  const ghostKey = drag ? transposeKey(drag.point.regionKey, drag.semitones) : null;

  return (
    <div
      className="lt-tempo-lane-overlay"
      data-lt-native-touch=""
      aria-label={t("transport.pitchLane.laneAria")}
      style={{ position: "absolute", inset: 0, cursor: drag ? "grabbing" : undefined }}
      onPointerDown={(event: ReactPointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        const hit = hitPitchEnvelopePoint(points, x, y, xOfSeconds, laneHeight);
        if (!hit) return;
        event.preventDefault();
        event.stopPropagation();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        const next: Drag = {
          point: hit,
          pointerId: event.pointerId,
          pointerType: event.pointerType,
          startClientX: event.clientX,
          startClientY: event.clientY,
          startY: semitonesToLaneY(hit.semitones, laneHeight),
          moved: false,
          seconds: hit.seconds,
          semitones: hit.semitones,
        };
        dragRef.current = next;
        setDrag(next);
      }}
      onPointerMove={(event) => {
        const current = dragRef.current;
        if (!current || current.pointerId !== event.pointerId) return;
        const dx = event.clientX - current.startClientX;
        const dy = event.clientY - current.startClientY;
        if (!current.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
        const { x } = localXY(event.currentTarget, event.clientX, event.clientY);
        // De lado no se toca el tono; en vertical, más despacio que el puntero.
        const semitones =
          Math.abs(dy) < DRAG_THRESHOLD_PX
            ? current.point.semitones
            : laneYToSemitones(current.startY + dy * laneDragScale(current.pointerType, event.shiftKey), laneHeight);
        let seconds = current.point.seconds;
        if (current.point.kind === "change" && Math.abs(dx) >= DRAG_THRESHOLD_PX) {
          const bounds = pitchPointMoveBounds(points, current.point);
          // En la rejilla si el imán está encendido; con Mayúsculas, libre.
          const target = snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), event.shiftKey);
          seconds = Math.min(bounds.max, Math.max(bounds.min, target));
        }
        const next = { ...current, moved: true, seconds, semitones };
        dragRef.current = next;
        setDrag(next);
      }}
      onPointerUp={(event) => {
        const current = dragRef.current;
        if (!current || current.pointerId !== event.pointerId) return;
        event.currentTarget.releasePointerCapture?.(event.pointerId);
        dragRef.current = null;
        setDrag(null);
        // Con el dedo, tocar un punto sin moverlo abre su menú (semitonos, borrar).
        if (!current.moved && current.pointerType === "touch") {
          actions.openPointMenu(event, current.point);
          return;
        }
        void finish(current);
      }}
      onPointerCancel={() => {
        dragRef.current = null;
        setDrag(null);
      }}
      onMouseDown={(event) => {
        if (event.button !== 0 || dragRef.current) return;
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        if (hitPitchEnvelopePoint(points, x, y, xOfSeconds, laneHeight)) return;
        onEmptyMouseDown(event);
      }}
      onDoubleClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        if (hitPitchEnvelopePoint(points, x, y, xOfSeconds, laneHeight)) return;
        const seconds = snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), event.shiftKey);
        if (pitchEnvelopeAt(points, seconds) === null) return;
        void actions.insertPoint(seconds, laneYToSemitones(y, laneHeight));
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        const hit = hitPitchEnvelopePoint(points, x, y, xOfSeconds, laneHeight);
        if (hit) actions.openPointMenu(event, hit);
        else actions.openLaneMenu(event, snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), event.shiftKey));
      }}
    >
      {drag?.moved ? (
        <div
          className={dragGhostClass(semitonesToLaneY(drag.semitones, laneHeight), "lt-pitch-drag-ghost")}
          style={{ transform: `translate(${xOfSeconds(drag.seconds)}px, ${semitonesToLaneY(drag.semitones, laneHeight)}px)` }}
        >
          <span className="lt-tempo-drag-ghost-dot" />
          <span className="lt-tempo-drag-ghost-label">
            {formatSemitoneLabel(drag.semitones)}
            {ghostKey ? ` · ${ghostKey}` : ""}
          </span>
        </div>
      ) : null}
    </div>
  );
}
