import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";
import { useTranslation } from "react-i18next";
import type { SongRegionSummary } from "@libretracks/shared/models";

import { setSongCrossfadeShape } from "../desktopApi";
import { clampCrossing, crossfadeCurvePaths, shapeKey, shapeOf } from "./crossfadeCurve";
import { crossfadeShapePreview, setCrossfadeShapePreview } from "./crossfadeShapePreview";
import { crossfadeWindows } from "./crossfadeWindows";
import "./crossfadeShapeHandle.css";

/** Área táctil mínima del tirador aunque el rombo se vea de 10 px. */
const HIT_AREA_PX = 24;

/**
 * El cruce al que lleva un arrastre: parte del inicial y se mueve la fracción
 * de ventana que el puntero ha recorrido; acotado y redondeado a 0,01.
 */
export function crossingAfterDrag(initial: number, deltaPx: number, windowWidthPx: number): number {
  if (!(windowWidthPx > 0)) return clampCrossing(initial);
  return clampCrossing(initial + deltaPx / windowWidthPx);
}

type Props = {
  regions: readonly SongRegionSummary[];
  /** Px por segundo CONFIRMADOS: el ruler aplica el zoom en vuelo con una transformación. */
  pixelsPerSecond: number;
  top: number;
  height: number;
};

type Drag = {
  pointerId: number;
  startClientX: number;
  scaleX: number;
  widthPx: number;
  initial: number;
  current: number;
  win: HTMLElement;
  handle: HTMLElement;
  incomingId: string;
};

/**
 * Un tirador (rombo) por ventana de crossfade en la regla, en el punto de
 * cruce. Arrastrarlo mueve el cruce entre 0,25 y 0,75; doble clic lo devuelve
 * a 0,5; Escape cancela. Durante el arrastre solo se escribe el DOM (posición
 * del tirador y trazo de las curvas): ningún `setState` por `pointermove`
 * (ver `timeline/regionHotspotBounds.ts`). Al soltar, un solo comando.
 * La forma vale para todos los clips de audio de la canción.
 */
export function CrossfadeShapeHandles({ regions, pixelsPerSecond, top, height }: Props) {
  const { t } = useTranslation();
  const dragRef = useRef<Drag | null>(null);
  const windows = crossfadeWindows(regions);
  // La vista previa de los clips se quita cuando la forma guardada la alcanza.
  const savedKeys = regions.map((entry) => `${entry.id}:${shapeKey(shapeOf(entry))}`).join("|");
  useEffect(() => {
    for (const entry of regions) {
      const preview = crossfadeShapePreview(entry.id);
      if (preview && shapeKey(preview) === shapeKey(shapeOf(entry)) && !dragRef.current) {
        setCrossfadeShapePreview(entry.id, null);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [savedKeys]);
  if (windows.length === 0 || !(pixelsPerSecond > 0)) return null;

  const paint = (drag: Drag, crossing: number, curve: string) => {
    drag.handle.style.left = `${crossing * 100}%`;
    setCrossfadeShapePreview(drag.incomingId, { curve: curve as never, crossing });
    drag.handle.setAttribute("aria-valuenow", String(Math.round(crossing * 100)));
    const paths = crossfadeCurvePaths({ curve: curve as never, crossing });
    drag.win.querySelector(".is-outgoing")?.setAttribute("d", paths.outgoing);
    drag.win.querySelector(".is-incoming")?.setAttribute("d", paths.incoming);
  };

  const cancel = (drag: Drag, curve: string) => {
    drag.win.dataset.dragging = "false";
    paint(drag, drag.initial, curve);
    setCrossfadeShapePreview(drag.incomingId, null);
    dragRef.current = null;
  };

  return (
    <>
      {windows.map((window) => {
        const incoming = regions.find((entry) => entry.id === window.incomingId);
        const shape = shapeOf(incoming);
        const paths = crossfadeCurvePaths(shape);
        const label = t("transport.menu.crossfadeCrossing");
        const commit = (crossing: number) => {
          if (Math.abs(crossing - shape.crossing) < 1e-3) {
            setCrossfadeShapePreview(window.incomingId, null);
            return;
          }
          setCrossfadeShapePreview(window.incomingId, { curve: shape.curve, crossing });
          void setSongCrossfadeShape(window.incomingId, shape.curve, crossing).catch(() =>
            setCrossfadeShapePreview(window.incomingId, null),
          );
        };
        const begin = (event: ReactPointerEvent<HTMLDivElement>) => {
          if (event.button !== 0) return;
          event.preventDefault();
          event.stopPropagation();
          const handle = event.currentTarget;
          const win = handle.parentElement as HTMLElement;
          const rect = win.getBoundingClientRect();
          const scaleX = win.offsetWidth > 0 ? rect.width / win.offsetWidth : 1;
          dragRef.current = {
            pointerId: event.pointerId,
            startClientX: event.clientX,
            scaleX: scaleX || 1,
            widthPx: win.offsetWidth,
            initial: shape.crossing,
            current: shape.crossing,
            win,
            handle,
            incomingId: window.incomingId,
          };
          win.dataset.dragging = "true";
          handle.setPointerCapture?.(event.pointerId);
          handle.focus();
        };
        const move = (event: ReactPointerEvent<HTMLDivElement>) => {
          const drag = dragRef.current;
          if (!drag || drag.pointerId !== event.pointerId) return;
          event.stopPropagation();
          drag.current = crossingAfterDrag(
            drag.initial,
            (event.clientX - drag.startClientX) / drag.scaleX,
            drag.widthPx,
          );
          paint(drag, drag.current, shape.curve);
        };
        const end = (event: ReactPointerEvent<HTMLDivElement>) => {
          const drag = dragRef.current;
          if (!drag || drag.pointerId !== event.pointerId) return;
          event.stopPropagation();
          drag.win.dataset.dragging = "false";
          dragRef.current = null;
          commit(drag.current);
        };
        const keyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
          const drag = dragRef.current;
          if (event.key === "Escape" && drag) {
            event.stopPropagation();
            cancel(drag, shape.curve);
          }
        };
        return (
          <div
            key={window.incomingId}
            className="lt-xf-shape"
            data-dragging="false"
            style={{
              left: window.startSeconds * pixelsPerSecond,
              width: window.seconds * pixelsPerSecond,
              top,
              height,
            }}
          >
            <svg className="lt-xf-shape-curves" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
              <path className="is-outgoing" d={paths.outgoing} vectorEffect="non-scaling-stroke" />
              <path className="is-incoming" d={paths.incoming} vectorEffect="non-scaling-stroke" />
            </svg>
            <div
              className="lt-xf-shape-handle"
              role="slider"
              tabIndex={0}
              aria-label={label}
              aria-valuemin={25}
              aria-valuemax={75}
              aria-valuenow={Math.round(shape.crossing * 100)}
              title={label}
              style={{ left: `${shape.crossing * 100}%`, width: HIT_AREA_PX, height: HIT_AREA_PX }}
              onPointerDown={begin}
              onPointerMove={move}
              onPointerUp={end}
              onPointerCancel={(event) => {
                const drag = dragRef.current;
                if (drag && drag.pointerId === event.pointerId) cancel(drag, shape.curve);
              }}
              onKeyDown={keyDown}
              onDoubleClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                commit(0.5);
              }}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
              }}
            >
              <span className="lt-xf-shape-diamond" />
            </div>
          </div>
        );
      })}
    </>
  );
}
