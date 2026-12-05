import { accentRgba } from "../../../shared/theme";
import { TRIM_EDGE_SLOP_PX, TRIM_MIN_CLIP_WIDTH_PX, TRIM_TOP_BAND_PX } from "./clipTrimDrag";

/**
 * Asas en los bordes del clip seleccionado: dicen «este borde se arrastra» y
 * dan un blanco visible para recortar o alargar, sobre todo con el dedo.
 *
 * Caen DENTRO del clip, pegadas al borde y por debajo de la franja de los
 * tiradores de fundido, así que quedan dentro de la zona que ya coge el borde
 * (`hitClipTrimEdge`): no hace falta otra prueba de impacto.
 */

/** Ancho del asa. Cabe en la holgura del ratón (TRIM_EDGE_SLOP_PX). */
export const TRIM_HANDLE_WIDTH_PX = Math.min(6, TRIM_EDGE_SLOP_PX);
const MIN_HANDLE_HEIGHT_PX = 14;
const MAX_HANDLE_HEIGHT_PX = 40;

export type TrimHandleRect = { x: number; y: number; width: number; height: number };

/** Las asas de un clip en pantalla, o [] si no caben (clip estrecho o bajo). */
export function clipTrimHandleRects(
  left: number,
  width: number,
  top: number,
  height: number,
): TrimHandleRect[] {
  if (width < TRIM_MIN_CLIP_WIDTH_PX) return [];
  const bandTop = top + TRIM_TOP_BAND_PX;
  const available = top + height - bandTop - 4;
  if (available < MIN_HANDLE_HEIGHT_PX) return [];
  const handleHeight = Math.min(MAX_HANDLE_HEIGHT_PX, Math.max(MIN_HANDLE_HEIGHT_PX, available * 0.45));
  const y = bandTop + (available - handleHeight) / 2;
  return [
    { x: left, y, width: TRIM_HANDLE_WIDTH_PX, height: handleHeight },
    { x: left + width - TRIM_HANDLE_WIDTH_PX, y, width: TRIM_HANDLE_WIDTH_PX, height: handleHeight },
  ];
}

export function drawClipTrimHandles(
  context: CanvasRenderingContext2D,
  clip: { left: number; width: number; top: number; height: number },
  canvasWidth: number,
) {
  const rects = clipTrimHandleRects(clip.left, clip.width, clip.top, clip.height);
  if (rects.length === 0) return;
  context.save();
  for (const rect of rects) {
    // Un borde fuera de pantalla no lleva asa.
    if (rect.x + rect.width < 0 || rect.x > canvasWidth) continue;
    context.fillStyle = accentRgba(0.95);
    context.beginPath();
    context.roundRect(rect.x, rect.y, rect.width, rect.height, 2);
    context.fill();
    // Dos rayitas de agarre.
    context.fillStyle = "rgba(12, 12, 12, 0.55)";
    const gripX = rect.x + rect.width / 2 - 0.5;
    const gripTop = rect.y + rect.height / 2 - 5;
    context.fillRect(gripX - 1, gripTop, 1, 10);
    context.fillRect(gripX + 1, gripTop, 1, 10);
  }
  context.restore();
}
