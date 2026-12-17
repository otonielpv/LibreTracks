import { accentHex } from "../../../shared/theme";
import { crossfadeClipMarks, type CrossfadeOverlap } from "./crossfadeClipMarks";

/**
 * Dibuja la X de crossfade en cada solape de dos clips de la misma pista dentro
 * de una ventana: dos curvas cruzadas (la saliente baja con el coseno, la
 * entrante sube con el seno) solo en el tramo común. Sin solapes no pinta nada.
 */
export function drawCrossfadeOverlapMarks(
  context: CanvasRenderingContext2D,
  overlaps: readonly CrossfadeOverlap[],
  top: number,
  height: number,
) {
  if (overlaps.length === 0) return;
  // Franja vertical con un margen para no tocar los bordes de la pista.
  const band = { top: top + 3, bottom: top + height - 3 };
  if (band.bottom <= band.top) return;

  context.save();
  context.strokeStyle = accentHex();
  context.lineWidth = 1.5;
  context.lineJoin = "round";
  for (const { window, span } of overlaps) {
    const marks = crossfadeClipMarks(window, span, band);
    if (!marks) continue;
    context.beginPath();
    marks.outgoing.forEach((point, index) => {
      if (index === 0) context.moveTo(point.x, point.y);
      else context.lineTo(point.x, point.y);
    });
    context.stroke();
    context.beginPath();
    marks.incoming.forEach((point, index) => {
      if (index === 0) context.moveTo(point.x, point.y);
      else context.lineTo(point.x, point.y);
    });
    context.stroke();
  }
  context.restore();
}
