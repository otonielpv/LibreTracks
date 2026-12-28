import { describe, expect, it } from "vitest";

import { drawWaveformSketch } from "./WaveformTileCache";
import type { ClipSummary, WaveformSummaryDto } from "../desktopApi";

/**
 * El boceto de baja resolución es lo que se ve mientras el tile de verdad está
 * en la cola. La primera versión **muestreaba** un pico por bucket de salida en
 * vez de agregar el máximo del tramo, y con miles de buckets de LOD por medio
 * los puntos caían donde caían: donde uno aterrizaba en un cruce por cero la
 * envolvente se estrangulaba, y el clip se dibujaba como una fila de lentes.
 *
 * No lo detectó ningún test —sólo se vio a ojo, en una captura— así que aquí
 * está el que sí lo detecta.
 */

/** Onda con picos ALTOS y ceros intercalados, que es lo que rompía el muestreo. */
function combWaveform(): WaveformSummaryDto {
  const maxPeaks: number[] = [];
  const minPeaks: number[] = [];
  for (let index = 0; index < 512; index += 1) {
    const loud = index % 2 === 0;
    maxPeaks.push(loud ? 0.9 : 0);
    minPeaks.push(loud ? -0.9 : 0);
  }
  return {
    waveformKey: "audio/comb.wav",
    version: 1,
    durationSeconds: 10,
    sampleRate: 48000,
    lods: [{ resolutionFrames: 256, bucketCount: 512, minPeaks, maxPeaks }],
  } as unknown as WaveformSummaryDto;
}

function clip(): ClipSummary {
  return {
    id: "clip-1",
    trackId: "track-1",
    filePath: "audio/comb.wav",
    waveformKey: "audio/comb.wav",
    timelineStartSeconds: 0,
    sourceStartSeconds: 0,
    sourceWindowDurationSeconds: 10,
    sourceDurationSeconds: 10,
    durationSeconds: 10,
    gain: 1,
  } as unknown as ClipSummary;
}

/** Registra los vértices del contorno para poder medirlo. */
function createTracingContext() {
  const points: Array<{ x: number; y: number }> = [];
  return {
    points,
    ctx: {
      save() {},
      restore() {},
      beginPath() {},
      closePath() {},
      fill() {},
      fillRect() {},
      moveTo(x: number, y: number) {
        points.push({ x, y });
      },
      lineTo(x: number, y: number) {
        points.push({ x, y });
      },
      set fillStyle(_value: string) {},
    } as unknown as CanvasRenderingContext2D,
  };
}

const RECT = {
  fromRatio: 0,
  toRatio: 1,
  left: 0,
  width: 400,
  top: 0,
  height: 100,
};

describe("drawWaveformSketch", () => {
  it("dibuja la onda con el volumen del clip, sin salirse de su canal", () => {
    const heightAt = (gain: number) => {
      const { points, ctx } = createTracingContext();
      drawWaveformSketch(ctx, { ...clip(), gain }, combWaveform(), RECT);
      return RECT.height / 2 - Math.min(...points.map((point) => point.y));
    };
    expect(heightAt(0.5)).toBeCloseTo(heightAt(1) / 2, 3);
    // 0.9 × 4 satura en el borde: 0.42 de la altura.
    expect(heightAt(4)).toBeCloseTo(42, 3);
  });

  it("agrega el máximo del tramo en vez de muestrear un punto", () => {
    const { points, ctx } = createTracingContext();
    expect(drawWaveformSketch(ctx, clip(), combWaveform(), RECT)).toBe(true);

    const centerY = RECT.top + RECT.height / 2;
    // Con una onda "peine" (picos altos y ceros alternados), agregar da SIEMPRE
    // el pico alto. Muestrear daría cero en la mitad de los buckets, que es lo
    // que dibujaba las lentes.
    const collapsed = points.filter(
      (point) => Math.abs(point.y - centerY) < 1,
    ).length;
    expect(collapsed).toBe(0);

    // Y la amplitud es la del pico real, no una fracción.
    const amplitude = Math.max(
      ...points.map((point) => Math.abs(point.y - centerY)),
    );
    expect(amplitude).toBeCloseTo(0.9 * RECT.height * 0.42, 5);
  });

  it("no fuerza hacia cero una onda con desplazamiento DC", () => {
    const waveform = combWaveform();
    const lod = waveform.lods[0];
    lod.minPeaks = lod.minPeaks!.map(() => 0.2);
    lod.maxPeaks = lod.maxPeaks!.map(() => 0.6);
    const { points, ctx } = createTracingContext();

    drawWaveformSketch(ctx, clip(), waveform, RECT);

    const centerY = RECT.top + RECT.height / 2;
    expect(points.every((point) => point.y < centerY)).toBe(true);
  });

  it("se queda dentro del rectángulo que se le da", () => {
    const { points, ctx } = createTracingContext();
    drawWaveformSketch(ctx, clip(), combWaveform(), {
      ...RECT,
      fromRatio: 0.5,
      toRatio: 0.75,
      left: 120,
      width: 60,
    });

    // Sin esto, el boceto de un tile que falta se pintaría sobre los tiles
    // vecinos que sí estaban rasterizados: el parpadeo que se vio a ojo.
    const xs = points.map((point) => point.x);
    expect(Math.min(...xs)).toBeGreaterThanOrEqual(120);
    expect(Math.max(...xs)).toBeLessThanOrEqual(180);
  });

  it("mantiene dos canales separados mientras llega el tile estéreo", () => {
    const waveform = combWaveform();
    const lod = waveform.lods[0];
    lod.minPeaksRight = lod.minPeaks!.map((peak) => peak * 0.5);
    lod.maxPeaksRight = lod.maxPeaks!.map((peak) => peak * 0.5);
    const { points, ctx } = createTracingContext();

    drawWaveformSketch(ctx, clip(), waveform, RECT);

    // Dos contornos, uno por canal, cada uno en su mitad. La versión anterior
    // dibujaba siempre un único canal a altura completa y saltaba al llegar el
    // tile definitivo.
    const half = points.length / 2;
    expect(points.length).toBeGreaterThan(0);
    expect(points.slice(0, half).every((point) => point.y < 50)).toBe(true);
    expect(points.slice(half).every((point) => point.y > 50)).toBe(true);
  });

  it("no dibuja nada si no hay sitio o no hay onda", () => {
    const narrow = createTracingContext();
    expect(
      drawWaveformSketch(narrow.ctx, clip(), combWaveform(), {
        ...RECT,
        width: 1,
      }),
    ).toBe(false);
    expect(narrow.points).toHaveLength(0);
  });
});

describe("drawWaveformSketch: resolución y estabilidad", () => {
  // Onda de 60 s con un LOD fino (256 frames) y otro grueso (4096).
  function twoLodWaveform(): WaveformSummaryDto {
    const make = (resolutionFrames: number) => {
      const count = Math.ceil((60 * 48000) / resolutionFrames);
      const maxPeaks = Array.from({ length: count }, (_, i) => (i % 7 === 0 ? 0.9 : 0.1));
      return {
        resolutionFrames,
        bucketCount: count,
        maxPeaks,
        minPeaks: maxPeaks.map((peak) => -peak),
      };
    };
    return {
      waveformKey: "audio/long.wav",
      version: 1,
      durationSeconds: 60,
      sampleRate: 48000,
      lods: [make(256), make(4096)],
    } as unknown as WaveformSummaryDto;
  }
  const longClip = {
    ...clip(),
    sourceWindowDurationSeconds: 60,
    sourceDurationSeconds: 60,
    durationSeconds: 60,
  } as ClipSummary;

  it("elige el LOD por lo que se ve, aunque sólo se pinte un trozo del clip", () => {
    // 1 s del clip a 400 px (400 px/s): hace falta el LOD fino. Elegirlo como
    // si 400 columnas cubriesen los 60 s cogía el de 16384 (bloques).
    const { points, ctx } = createTracingContext();
    drawWaveformSketch(ctx, longClip, twoLodWaveform(), {
      fromRatio: 10 / 60,
      toRatio: 11 / 60,
      left: 0,
      width: 400,
      top: 0,
      height: 100,
      maxBuckets: 400,
    });
    // Un pico alto cada 7 valores del LOD: en 1 s hay ~27 con el fino
    // (256 frames) y ~2 con el grueso (4096). Se cuentan los tramos altos del
    // contorno superior.
    const top = points.slice(0, points.length / 2);
    let peaks = 0;
    for (let i = 0; i < top.length; i += 1) {
      const high = top[i].y < 50 - 0.5 * 42;
      const wasHigh = i > 0 && top[i - 1].y < 50 - 0.5 * 42;
      if (high && !wasHigh) peaks += 1;
    }
    expect(peaks).toBeGreaterThan(15);
  });

  it("mover el borde del clip no cambia las columnas que siguen visibles", () => {
    // Recortar el PRINCIPIO a 10 px/s: borde e inicio en la fuente se mueven
    // juntos. Las columnas en el tramo que sigue visible deben ser idénticas.
    const tops = (trimSeconds: number) => {
      const { points, ctx } = createTracingContext();
      const duration = 30 - trimSeconds;
      drawWaveformSketch(
        ctx,
        {
          ...longClip,
          sourceStartSeconds: trimSeconds,
          durationSeconds: duration,
          sourceWindowDurationSeconds: duration,
        },
        twoLodWaveform(),
        {
          fromRatio: 0,
          toRatio: 1,
          left: 0.3 + trimSeconds * 10,
          width: duration * 10,
          top: 0,
          height: 100,
          maxBuckets: Math.ceil(duration * 10),
        },
      );
      return points
        .filter((p) => p.x > 40 && p.x < 200 && p.y < 50)
        .map((p) => `${p.x.toFixed(3)}:${p.y.toFixed(3)}`);
    };
    expect(tops(1.234)).toEqual(tops(0));
  });
});
