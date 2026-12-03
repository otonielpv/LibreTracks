/**
 * Dibuja el carril de automatización de tempo: la curva del tempo que suena,
 * un punto por cambio y los cambios de compás abajo. Los puntos de velocidad
 * (los que cambian la velocidad del audio) van rellenos; los que solo
 * describen el tempo grabado, huecos; el arranque de cada canción, cuadrado.
 * La geometría sale de `tempo/tempoEnvelope`, la misma que usa la capa de
 * interacción para coger los puntos.
 */
import { accentRgba, themedRgba } from "../../../shared/theme";
import type { SongView } from "../desktopApi";
import { secondsToScreenX } from "../timeline/timelineMath";
import {
  bpmToLaneY,
  formatTempoBpm,
  TEMPO_POINT_RADIUS,
  tempoEnvelopePoints,
  tempoEnvelopeRange,
  tempoEnvelopeSegments,
  type TempoEnvelopePoint,
} from "../tempo/tempoEnvelope";

type LaneView = {
  song: SongView;
  cameraX: number;
  /** Píxeles por segundo (el `zoomLevel` del snapshot). */
  zoomLevel: number;
  width: number;
};

export function drawTempoLane(
  context: CanvasRenderingContext2D,
  view: LaneView,
  trackTop: number,
  rowHeight: number,
) {
  const points = tempoEnvelopePoints(view.song);
  const range = tempoEnvelopeRange(points);
  const x = (seconds: number) => secondsToScreenX(seconds, view.cameraX, view.zoomLevel);
  const y = (bpm: number) => trackTop + bpmToLaneY(bpm, rowHeight, range);

  context.save();

  // Fondo de las canciones: fuera de ellas no hay curva.
  for (const region of view.song.regions ?? []) {
    const left = x(region.startSeconds);
    const right = x(region.endSeconds);
    if (right < 0 || left > view.width) continue;
    context.fillStyle = accentRgba(0.05);
    context.fillRect(left, trackTop + 1, right - left, rowHeight - 2);
  }

  // Líneas guía de la escala (abajo, en medio y arriba) con su tempo.
  context.font = '600 9px "Space Grotesk", sans-serif';
  context.textBaseline = "middle";
  for (const bpm of [range.low, (range.low + range.high) / 2, range.high]) {
    const lineY = Math.round(y(bpm)) + 0.5;
    context.strokeStyle = themedRgba(186, 202, 197, 0.12);
    context.lineWidth = 1;
    context.beginPath();
    context.moveTo(0, lineY);
    context.lineTo(view.width, lineY);
    context.stroke();
    context.fillStyle = themedRgba(186, 202, 197, 0.45);
    context.fillText(formatTempoBpm(bpm), 4, lineY - 5);
  }

  // La curva: plana hasta el siguiente punto, inclinada en las rampas, con un
  // escalón vertical en cada cambio dentro de una canción.
  const segments = tempoEnvelopeSegments(points);
  context.strokeStyle = accentRgba(0.9);
  context.lineWidth = 1.6;
  context.fillStyle = accentRgba(0.1);
  let previous: (typeof segments)[number] | null = null;
  for (const segment of segments) {
    const x0 = x(segment.fromSeconds);
    const x1 = x(segment.toSeconds);
    if (x1 < -2 || x0 > view.width + 2) {
      previous = segment;
      continue;
    }
    const y0 = y(segment.fromBpm);
    const y1 = y(segment.toBpm);
    // Relleno bajo la curva, como la envolvente de Ableton.
    const floor = trackTop + rowHeight - 1;
    context.beginPath();
    context.moveTo(x0, floor);
    context.lineTo(x0, y0);
    context.lineTo(x1, y1);
    context.lineTo(x1, floor);
    context.closePath();
    context.fill();

    context.beginPath();
    const continues = previous && Math.abs(previous.toSeconds - segment.fromSeconds) < 1e-6;
    if (continues && previous) {
      context.moveTo(x0, y(previous.toBpm));
      context.lineTo(x0, y0);
    } else {
      context.moveTo(x0, y0);
    }
    context.lineTo(x1, y1);
    context.stroke();
    previous = segment;
  }

  for (const point of points) {
    drawTempoPoint(context, point, x(point.seconds), y(point.bpm), view.width);
  }

  // Cambios de tono audibles: una etiqueta lila arriba, con los semitonos.
  context.font = '700 9px "Space Grotesk", sans-serif';
  context.textBaseline = "top";
  for (const region of view.song.regions ?? []) {
    for (const change of region.pitchChanges ?? []) {
      const changeX = Math.round(x(change.startSeconds)) + 0.5;
      if (changeX < -40 || changeX > view.width + 10) continue;
      const label = `♯ ${change.semitones > 0 ? "+" : ""}${change.semitones}`;
      context.strokeStyle = "rgba(178, 140, 255, 0.9)";
      context.beginPath();
      context.moveTo(changeX, trackTop + 2);
      context.lineTo(changeX, trackTop + rowHeight - 2);
      context.stroke();
      context.fillStyle = "rgba(178, 140, 255, 1)";
      context.fillText(label, changeX + 3, trackTop + 2);
    }
  }

  // Cambios de compás de cada canción, abajo.
  context.font = '700 9px "Space Grotesk", sans-serif';
  context.textBaseline = "alphabetic";
  for (const marker of view.song.timeSignatureMarkers ?? []) {
    const markerX = Math.round(x(marker.startSeconds)) + 0.5;
    if (markerX < -30 || markerX > view.width + 10) continue;
    context.strokeStyle = themedRgba(186, 202, 197, 0.35);
    context.beginPath();
    context.moveTo(markerX, trackTop + rowHeight - 12);
    context.lineTo(markerX, trackTop + rowHeight - 2);
    context.stroke();
    context.fillStyle = themedRgba(186, 202, 197, 0.85);
    context.fillText(marker.signature, markerX + 3, trackTop + rowHeight - 3);
  }

  context.restore();
}

function drawTempoPoint(
  context: CanvasRenderingContext2D,
  point: TempoEnvelopePoint,
  pointX: number,
  pointY: number,
  width: number,
) {
  if (pointX < -40 || pointX > width + 40) return;
  const r = TEMPO_POINT_RADIUS;
  context.lineWidth = 1.5;
  context.strokeStyle = accentRgba(1);
  context.fillStyle = point.kind === "describe" ? themedRgba(20, 24, 24, 0.95) : accentRgba(1);
  context.beginPath();
  if (point.kind === "regionStart") {
    context.rect(pointX - r, pointY - r, r * 2, r * 2);
  } else {
    context.arc(pointX, pointY, r, 0, Math.PI * 2);
  }
  context.fill();
  context.stroke();

  // Etiqueta con el tempo, encima del punto.
  const label = formatTempoBpm(point.bpm);
  context.font = '700 10px "Space Grotesk", sans-serif';
  context.textBaseline = "alphabetic";
  context.fillStyle = point.kind === "describe" ? themedRgba(186, 202, 197, 0.8) : accentRgba(1);
  context.fillText(label, pointX + r + 3, pointY - r - 1);
}
