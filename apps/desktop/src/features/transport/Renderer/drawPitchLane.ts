/**
 * Dibuja el carril de tono: escalones de semitonos por canción, con una línea
 * en 0 (tono original), un punto cuadrado en el arranque de cada canción y uno
 * redondo por cambio de tono, cada uno con su «+2» y la escala que suena.
 * Geometría de `tempo/pitchEnvelope`, la misma que usa la capa de interacción.
 */
import { transposeKey } from "@libretracks/shared/models";

import { themedRgba } from "../../../shared/theme";
import type { SongView } from "../desktopApi";
import { secondsToScreenX } from "../timeline/timelineMath";
import {
  formatSemitoneLabel,
  pitchEnvelopePoints,
  pitchEnvelopeSegments,
  semitonesToLaneY,
} from "../tempo/pitchEnvelope";

const LILAC = (alpha: number) => `rgba(178, 140, 255, ${alpha})`;

type LaneView = { song: SongView; cameraX: number; zoomLevel: number; width: number };

export function drawPitchLane(
  context: CanvasRenderingContext2D,
  view: LaneView,
  trackTop: number,
  rowHeight: number,
) {
  const points = pitchEnvelopePoints(view.song);
  const x = (seconds: number) => secondsToScreenX(seconds, view.cameraX, view.zoomLevel);
  const y = (semitones: number) => trackTop + semitonesToLaneY(semitones, rowHeight);

  context.save();
  for (const region of view.song.regions ?? []) {
    const left = x(region.startSeconds);
    const right = x(region.endSeconds);
    if (right < 0 || left > view.width) continue;
    context.fillStyle = LILAC(0.05);
    context.fillRect(left, trackTop + 1, right - left, rowHeight - 2);
  }

  // Referencias: el tono original (0) y ±12.
  context.font = '600 9px "Space Grotesk", sans-serif';
  context.textBaseline = "middle";
  for (const semitones of [12, 0, -12]) {
    const lineY = Math.round(y(semitones)) + 0.5;
    context.strokeStyle = themedRgba(186, 202, 197, semitones === 0 ? 0.25 : 0.1);
    context.lineWidth = 1;
    context.beginPath();
    context.moveTo(0, lineY);
    context.lineTo(view.width, lineY);
    context.stroke();
    context.fillStyle = themedRgba(186, 202, 197, 0.45);
    context.fillText(formatSemitoneLabel(semitones), 4, lineY - 5);
  }

  // Escalones: plano hasta el siguiente punto, con su salto vertical.
  const segments = pitchEnvelopeSegments(points);
  context.strokeStyle = LILAC(0.95);
  context.lineWidth = 1.8;
  segments.forEach((segment, index) => {
    const x0 = x(segment.fromSeconds);
    const x1 = x(segment.toSeconds);
    if (x1 < -2 || x0 > view.width + 2) return;
    const lineY = y(segment.semitones);
    context.beginPath();
    const previous = segments[index - 1];
    if (previous && Math.abs(previous.toSeconds - segment.fromSeconds) < 1e-6) {
      context.moveTo(x0, y(previous.semitones));
      context.lineTo(x0, lineY);
    } else {
      context.moveTo(x0, lineY);
    }
    context.lineTo(x1, lineY);
    context.stroke();
  });

  context.font = '700 10px "Space Grotesk", sans-serif';
  context.textBaseline = "alphabetic";
  for (const point of points) {
    const pointX = x(point.seconds);
    if (pointX < -60 || pointX > view.width + 40) continue;
    const pointY = y(point.semitones);
    context.fillStyle = LILAC(1);
    context.strokeStyle = LILAC(1);
    context.beginPath();
    if (point.kind === "regionStart") context.rect(pointX - 4, pointY - 4, 8, 8);
    else context.arc(pointX, pointY, 4, 0, Math.PI * 2);
    context.fill();
    const key = point.regionKey ? transposeKey(point.regionKey, point.semitones) : null;
    context.fillText(
      `${formatSemitoneLabel(point.semitones)}${key ? ` · ${key}` : ""}`,
      pointX + 7,
      pointY - 5,
    );
  }
  context.restore();
}
