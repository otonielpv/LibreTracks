import type { RefObject } from "react";
import { useTranslation } from "react-i18next";

import { formatCrossfadeSeconds } from "./crossfadeWindows";
import type { SongDropOutcome } from "./songDropOutcome";
import "./crossfadeDragPreview.css";

/** Curva de potencia igual muestreada (la misma que el motor, D5): la saliente
 * cae con cos(πx/2) y la entrante sube con sin(πx/2). Coordenadas 0–100. */
function curvePath(rising: boolean): string {
  const points: string[] = [];
  const steps = 24;
  for (let step = 0; step <= steps; step += 1) {
    const x = step / steps;
    const gain = rising ? Math.sin((Math.PI * x) / 2) : Math.cos((Math.PI * x) / 2);
    points.push(`${(x * 100).toFixed(2)},${(100 - gain * 100).toFixed(2)}`);
  }
  return `M${points.join(" L")}`;
}

const OUTGOING_PATH = curvePath(false);
const INCOMING_PATH = curvePath(true);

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
        <path className="is-outgoing" d={OUTGOING_PATH} vectorEffect="non-scaling-stroke" />
        <path className="is-incoming" d={INCOMING_PATH} vectorEffect="non-scaling-stroke" />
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
  const seconds = element.querySelector<HTMLElement>(".lt-xf-drag-preview-seconds");
  if (seconds) seconds.textContent = kind === "glue" ? "" : `${formatCrossfadeSeconds(outcome.seconds)} s`;
}
