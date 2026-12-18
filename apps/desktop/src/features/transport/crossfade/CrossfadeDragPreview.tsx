import type { RefObject } from "react";
import { useTranslation } from "react-i18next";

import { formatCrossfadeSeconds } from "./crossfadeWindows";
import type { SongDropOutcome } from "./songDropOutcome";
import "./crossfadeDragPreview.css";

import { DEFAULT_SHAPE, crossfadeCurvePaths, shapeKey } from "./crossfadeCurve";

const DEFAULT_PATHS = crossfadeCurvePaths(DEFAULT_SHAPE);

type Props = {
  elementRef: RefObject<HTMLDivElement | null>;
  top: number;
  height: number;
};

/**
 * Vista previa del crossfade mientras se arrastra una canción en la DAW: la
 * ventana con las dos curvas fundiéndose y una etiqueta con lo que pasará al
 * soltar. React la pinta UNA vez, oculta; el arrastre la mueve y la rellena
 * escribiendo en el DOM (`applyCrossfadeDragPreview`), sin un render por
 * `pointermove` (ver `timeline/regionHotspotBounds.ts`).
 */
export function CrossfadeDragPreview({ elementRef, top, height }: Props) {
  const { t } = useTranslation();
  return (
    <div
      ref={elementRef}
      className="lt-xf-drag-preview"
      data-kind="none"
      aria-hidden="true"
      style={{ top, height }}
    >
      <svg className="lt-xf-drag-preview-curves" viewBox="0 0 100 100" preserveAspectRatio="none">
        <path className="is-outgoing" d={DEFAULT_PATHS.outgoing} vectorEffect="non-scaling-stroke" />
        <path className="is-incoming" d={DEFAULT_PATHS.incoming} vectorEffect="non-scaling-stroke" />
      </svg>
      <span className="lt-xf-drag-preview-label">
        <span className="is-crossfade">{t("transport.crossfadePreview.crossfade")}</span>
        <span className="is-join">{t("transport.crossfadePreview.join")}</span>
        <span className="is-glue">{t("transport.crossfadePreview.glue")}</span>
        <span className="lt-xf-drag-preview-seconds" />
        <span className="is-max">{t("transport.crossfadePreview.max")}</span>
      </span>
    </div>
  );
}

/**
 * Coloca y rellena la vista previa. `startSeconds` es el inicio en vuelo de la
 * canción arrastrada; `pixelsPerSecond`, el confirmado (contenido del ruler,
 * igual que las bandas). `null` la oculta.
 */
export function applyCrossfadeDragPreview(
  element: HTMLElement | null,
  outcome: SongDropOutcome | null,
  startSeconds: number,
  pixelsPerSecond: number,
) {
  if (!element) return;
  const kind = outcome && outcome.outgoing ? outcome.kind : "none";
  element.dataset.kind = kind;
  if (kind === "none" || !outcome?.outgoing) return;
  const windowStart = kind === "glue" ? outcome.outgoing.endSeconds : startSeconds;
  const width = kind === "glue" ? 0 : outcome.seconds * pixelsPerSecond;
  element.style.left = `${windowStart * pixelsPerSecond}px`;
  element.style.width = `${width}px`;
  element.classList.toggle("is-at-max", outcome.atMax);
  // Las curvas solo se reescriben cuando cambia la forma, nunca por pointermove.
  const key = shapeKey(outcome.shape);
  if (element.dataset.shape !== key) {
    element.dataset.shape = key;
    const paths = crossfadeCurvePaths(outcome.shape);
    element.querySelector(".is-outgoing")?.setAttribute("d", paths.outgoing);
    element.querySelector(".is-incoming")?.setAttribute("d", paths.incoming);
  }
  const seconds = element.querySelector<HTMLElement>(".lt-xf-drag-preview-seconds");
  if (seconds) seconds.textContent = kind === "glue" ? "" : `${formatCrossfadeSeconds(outcome.seconds)} s`;
}
