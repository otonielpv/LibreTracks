import {
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { SongView } from "@libretracks/shared/models";

import { screenXToSeconds, secondsToScreenX } from "../timeline/timelineMath";
import {
  bpmToLaneY,
  clampTempo,
  formatTempoBpm,
  hitTempoEnvelopePoint,
  laneYToBpm,
  tempoEnvelopeBpmAt,
  tempoEnvelopePoints,
  tempoEnvelopeRange,
  tempoPointMoveBounds,
  type TempoEnvelopePoint,
} from "./tempoEnvelope";
import { dragGhostClass, laneDragScale } from "./laneDrag";
import { snapLaneSeconds } from "./laneSnap";

/** Lo que el carril pide al resto de la app (ver `timelineMenus`). */
export type TempoLaneActions = {
  setPointBpm: (point: TempoEnvelopePoint, bpm: number) => Promise<void> | void;
  movePoint: (point: TempoEnvelopePoint, seconds: number, bpm: number | null) => Promise<void> | void;
  insertPoint: (seconds: number, bpm?: number) => Promise<void> | void;
  openPointMenu: (event: ReactMouseEvent, point: TempoEnvelopePoint) => void;
  openLaneMenu: (event: ReactMouseEvent, seconds: number) => void;
};

type TempoLaneOverlayProps = {
  song: SongView;
  laneHeight: number;
  /** Cámara y zoom VIVOS (los mismos que pinta el canvas). */
  getCameraX: () => number;
  getPixelsPerSecond: () => number;
  actions: TempoLaneActions;
  /** Un clic en vacío se comporta como en cualquier carril (mueve el cabezal). */
  onEmptyMouseDown: (event: ReactMouseEvent<HTMLDivElement>) => void;
};

type Drag = {
  point: TempoEnvelopePoint;
  pointerId: number;
  pointerType: string;
  startClientX: number;
  startClientY: number;
  startY: number;
  moved: boolean;
  seconds: number;
  bpm: number;
};

/** Píxeles que el puntero ha de recorrer antes de que un clic sea arrastre. */
const DRAG_THRESHOLD_PX = 3;

/**
 * El tempo que sale de la altura del puntero: a BPM entero, que con el dedo
 * (sin Mayúsculas) es lo único que se puede querer; con Mayúsculas, centésimas.
 */
export function roundLaneBpm(bpm: number, fine: boolean): number {
  return fine ? Math.round(bpm * 100) / 100 : Math.round(bpm);
}

/**
 * La capa que recibe el puntero sobre el carril de tempo. El canvas pinta la
 * curva (Renderer/drawTempoLane); aquí solo se cogen los puntos, se enseña el
 * arrastre en curso y se manda el cambio al soltar.
 *
 * - Arrastrar un punto arriba/abajo cambia el tempo desde ahí (Mayúsculas =
 *   ajuste fino); a los lados lo mueve (solo puntos de velocidad).
 * - Doble clic en la curva añade un punto en ese instante y con ese tempo.
 * - Clic derecho: el menú del punto o del carril.
 */
export function TempoLaneOverlay({
  song,
  laneHeight,
  getCameraX,
  getPixelsPerSecond,
  actions,
  onEmptyMouseDown,
}: TempoLaneOverlayProps) {
  const { t } = useTranslation();
  const [drag, setDrag] = useState<Drag | null>(null);
  const dragRef = useRef<Drag | null>(null);

  const points = tempoEnvelopePoints(song);
  const range = tempoEnvelopeRange(points);

  /** Coordenadas del puntero dentro del carril, deshaciendo el zoom de la UI. */
  const localXY = (element: HTMLElement, clientX: number, clientY: number) => {
    const rect = element.getBoundingClientRect();
    const scaleX = rect.width > 0 ? element.offsetWidth / rect.width : 1;
    const scaleY = rect.height > 0 ? element.offsetHeight / rect.height : 1;
    return {
      x: (clientX - rect.left) * (scaleX || 1),
      y: (clientY - rect.top) * (scaleY || 1),
    };
  };
  const secondsAtX = (x: number) => screenXToSeconds(x, getCameraX(), getPixelsPerSecond());
  const xOfSeconds = (seconds: number) =>
    secondsToScreenX(seconds, getCameraX(), getPixelsPerSecond());

  const finish = async (current: Drag) => {
    if (!current.moved) return;
    const { point } = current;
    const bpmChanged = Math.abs(current.bpm - point.bpm) >= 0.005;
    const secondsChanged =
      point.kind === "speed" && Math.abs(current.seconds - point.seconds) >= 1e-3;
    if (secondsChanged) {
      await actions.movePoint(point, current.seconds, bpmChanged ? current.bpm : null);
    } else if (bpmChanged) {
      await actions.setPointBpm(point, current.bpm);
    }
  };

  return (
    <div
      className="lt-tempo-lane-overlay"
      data-lt-native-touch=""
      aria-label={t("transport.tempoLane.laneAria")}
      style={{ position: "absolute", inset: 0, cursor: drag ? "grabbing" : undefined }}
      onPointerDown={(event: ReactPointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        const hit = hitTempoEnvelopePoint(points, x, y, xOfSeconds, laneHeight, range);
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
          startY: bpmToLaneY(hit.bpm, laneHeight, range),
          moved: false,
          seconds: hit.seconds,
          bpm: hit.bpm,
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
        // Mayúsculas: libre, como en el resto de arrastres. Sin rejilla en el
        // tiempo y una décima del recorrido en el tempo, para afinar.
        const free = event.shiftKey;
        // De lado no se toca el tempo; en vertical, a BPM entero salvo al afinar.
        const bpm =
          Math.abs(dy) < DRAG_THRESHOLD_PX
            ? current.point.bpm
            : roundLaneBpm(
                laneYToBpm(current.startY + dy * laneDragScale(current.pointerType, free), laneHeight, range),
                free,
              );
        let seconds = current.point.seconds;
        if (current.point.kind === "speed" && Math.abs(dx) >= DRAG_THRESHOLD_PX) {
          const bounds = tempoPointMoveBounds(points, current.point);
          const target = snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), free);
          seconds = Math.min(bounds.max, Math.max(bounds.min, target));
        }
        const next = { ...current, moved: true, seconds, bpm };
        dragRef.current = next;
        setDrag(next);
      }}
      onPointerUp={(event) => {
        const current = dragRef.current;
        if (!current || current.pointerId !== event.pointerId) return;
        event.currentTarget.releasePointerCapture?.(event.pointerId);
        dragRef.current = null;
        setDrag(null);
        // Con el dedo no hay clic derecho a mano: tocar un punto sin moverlo
        // abre su menú (escribir el tempo, rampa, borrar).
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
        // Un punto ya lo ha cogido el pointerdown; el resto del carril busca.
        if (event.button !== 0 || dragRef.current) return;
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        if (hitTempoEnvelopePoint(points, x, y, xOfSeconds, laneHeight, range)) return;
        onEmptyMouseDown(event);
      }}
      onDoubleClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        if (hitTempoEnvelopePoint(points, x, y, xOfSeconds, laneHeight, range)) return;
        const seconds = snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), event.shiftKey);
        if (tempoEnvelopeBpmAt(points, seconds) === null) return;
        void actions.insertPoint(
          seconds,
          clampTempo(roundLaneBpm(laneYToBpm(y, laneHeight, range), event.shiftKey)),
        );
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const { x, y } = localXY(event.currentTarget, event.clientX, event.clientY);
        const hit = hitTempoEnvelopePoint(points, x, y, xOfSeconds, laneHeight, range);
        if (hit) actions.openPointMenu(event, hit);
        else actions.openLaneMenu(event, snapLaneSeconds(song, secondsAtX(x), getPixelsPerSecond(), event.shiftKey));
      }}
    >
      {drag?.moved ? (
        <TempoDragGhost
          x={xOfSeconds(drag.seconds)}
          y={bpmToLaneY(drag.bpm, laneHeight, range)}
          bpm={drag.bpm}
          originalBpm={drag.point.bpm}
        />
      ) : null}
    </div>
  );
}

/** El punto que se arrastra, con su tempo nuevo, mientras no se suelta. */
function TempoDragGhost({
  x,
  y,
  bpm,
  originalBpm,
}: {
  x: number;
  y: number;
  bpm: number;
  originalBpm: number;
}) {
  const percent = Math.round((bpm / originalBpm) * 100);
  return (
    <div className={dragGhostClass(y)} style={{ transform: `translate(${x}px, ${y}px)` }}>
      <span className="lt-tempo-drag-ghost-dot" />
      <span className="lt-tempo-drag-ghost-label">
        {formatTempoBpm(bpm)} BPM{percent !== 100 ? ` · ${percent}%` : ""}
      </span>
    </div>
  );
}
