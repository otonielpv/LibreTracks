import { describe, expect, it, vi } from "vitest";

const waveformTileRequests = vi.hoisted(() => [] as Array<{ pixelsPerSecond: number }>);
// Un resumen parcial se pinta DIRECTO (drawWaveformSketch), nunca por la cache
// de tiles; el espia deja comprobar cual de las dos rutas tomo cada clip.
const sketchCalls = vi.hoisted(
  () => [] as Array<{ fromRatio: number; toRatio: number; maxBuckets?: number; opacity?: number }>,
);

// Umbral de detalle del mock: 0 = el pintado directo nunca aplica (todo zoom
// queda «por encima»), así estos tests siguen el camino de tiles; el test del
// pintado directo lo sube.
const detailThreshold = vi.hoisted(() => ({ pixelsPerSecond: 0 }));

vi.mock("./WaveformTileCache", () => {
  return {
    WAVEFORM_TILE_WIDTH_PX: 1024,
    WAVEFORM_TILE_OPACITY: 0.72,
    waveformDetailThresholdPixelsPerSecond: () => detailThreshold.pixelsPerSecond,
    getWaveformRenderPixelsPerSecond: (pixelsPerSecond: number) =>
      pixelsPerSecond,
    WAVEFORM_TILE_FRAME_BUDGET_MS: 4,
    drawWaveformSketch: (
      _context: unknown,
      _clip: unknown,
      _waveform: unknown,
      rect: { fromRatio: number; toRatio: number; maxBuckets?: number; opacity?: number },
    ) => {
      sketchCalls.push(rect);
      return true;
    },
    tileNamespace: () => "ns",
    tileHeightForLane: (height: number) => (height <= 32 ? 32 : 256),
    WaveformTileCache: class {
      // El pintado vacia la cola de pendientes al empezar (paso 04).
      beginPaint() {}

      drainPendingTiles() {
        return 0;
      }

      hasPendingTiles() {
        return false;
      }

      getTile(request: { pixelsPerSecond: number }) {
        waveformTileRequests.push(request);
        return {
          canvas: { width: 64, height: 32 },
          tileStartPixel: 0,
          tileWidth: 64,
        };
      }

      // El pintado publica el estado de la caché en el HUD una vez por frame
      // (docs/plans/completed/ui-performance, paso 01). El doble tiene que ofrecerlo o
      // drawTrackClipsLayer revienta.
      stats() {
        return { entries: 1, bytes: 64 * 32 * 4 };
      }
    },
  };
});

// drawTracks reads pending-import labels from the i18n singleton; importing the
// config here initializes it so `i18n.t` resolves to real strings (in the app
// it's initialized at startup). Assertions resolve labels through the same
// instance so they stay language-agnostic (the test env may default to es).
import i18n from "../../../shared/i18n";
import { drawTrackClipsLayer, folderCaptionFontSizes } from "./drawTracks";
import { TRACK_HEIGHT_MAX, TRACK_HEIGHT_MIN } from "../constants";
import { buildTrackRowLayout } from "../tracks/trackLayout";
import type {
  TrackSceneSnapshot,
  TimelineViewportMetrics,
} from "./TimelineRenderer";

// Path2D no existe en jsdom; la rejilla de la banda de carpeta lo necesita.
if (typeof (globalThis as Record<string, unknown>).Path2D === "undefined") {
  (globalThis as Record<string, unknown>).Path2D = class {
    moveTo() {}
    lineTo() {}
  };
}

function createContextSpy() {
  return {
    save: vi.fn(),
    restore: vi.fn(),
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    beginPath: vi.fn(),
    roundRect: vi.fn(),
    clip: vi.fn(),
    fillText: vi.fn(),
    stroke: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    drawImage: vi.fn(),
    rect: vi.fn(),
    fill: vi.fn(),
    set fillStyle(_value: string) {},
    set strokeStyle(_value: string) {},
    set lineWidth(_value: number) {},
    set font(_value: string) {},
    set textAlign(_value: string) {},
    set textBaseline(_value: string) {},
  } as unknown as CanvasRenderingContext2D;
}

/** Rebuild the row layout after a test changes the fixture's visible tracks. */
function syncRowLayout(snapshot: TrackSceneSnapshot) {
  snapshot.trackLayout = buildTrackRowLayout(
    snapshot.visibleTracks,
    snapshot.trackHeight,
  );
}

function createSnapshot(withWaveform: boolean): TrackSceneSnapshot {
  const snapshot: TrackSceneSnapshot = {
    width: 1200,
    height: 200,
    trackHeight: 80,
    trackLayout: buildTrackRowLayout([], 80),
    song: {
      id: "song-1",
      title: "Song",
      bpm: 120,
      timeSignature: "4/4",
      durationSeconds: 180,
      tempoMarkers: [],
      timeSignatureMarkers: [],
      regions: [],
      sectionMarkers: [],
      tracks: [
        {
          id: "track-1",
          name: "Lead",
          kind: "audio",
          parentTrackId: null,
          depth: 0,
          hasChildren: false,
          volume: 1,
          pan: 0,
          muted: false,
          solo: false,
          audioTo: "master",
          transposeEnabled: false,
        },
      ],
      clips: [],
      projectRevision: 1,
    },
    visibleTracks: [
      {
        id: "track-1",
        name: "Lead",
        kind: "audio",
        parentTrackId: null,
        depth: 0,
        hasChildren: false,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
    ],
    clipsByTrack: {
      "track-1": [
        {
          id: "clip-1",
          trackId: "track-1",
          trackName: "Lead",
          filePath: "audio/lead.wav",
          waveformKey: "audio/lead.wav",
          isMissing: false,
          timelineStartSeconds: 0,
          sourceStartSeconds: 0,
          sourceWindowDurationSeconds: 45,
          sourceDurationSeconds: 45,
          durationSeconds: 45,
          gain: 1,
        },
      ],
    },
    waveformCache: withWaveform
      ? {
          "audio/lead.wav": {
            waveformKey: "audio/lead.wav",
            version: 1,
            durationSeconds: 45,
            sampleRate: 48000,
            lods: [
              {
                resolutionFrames: 2048,
                bucketCount: 4,
                minPeaks: [-0.2, -0.4, -0.3, -0.1],
                maxPeaks: [0.2, 0.4, 0.3, 0.1],
              },
            ],
          },
        }
      : {},
    pixelsPerSecond: 120,
    zoomLevel: 120,
    timelineGrid: {
      bars: [],
      beats: [],
      subdivisions: [],
      markers: [],
      beatsPerBar: 4,
      beatDurationSeconds: 0.5,
      showBeatLabels: true,
      showBeatGridLines: true,
      barLabelStep: 1,
      subdivisionPerBeat: 4,
      snapIntervalSeconds: 0.125,
      visibleStartSeconds: 0,
      visibleEndSeconds: 10,
    },
    selectedClipId: null,
    selectedClipIds: [],
    clipPreviewSecondsRef: { current: {} },
    clipPreviewTrackIdRef: { current: {} },
    cameraX: 0,
  };
  syncRowLayout(snapshot);
  return snapshot;
}

const viewport: TimelineViewportMetrics = {
  scrollTop: 0,
  height: 200,
};

describe("drawTrackClipsLayer", () => {
  it("renders an analyzing placeholder when the waveform is pending", () => {
    const context = createContextSpy();

    drawTrackClipsLayer(context, createSnapshot(false), viewport);

    // Resolved through i18n like every other clip label — it was the one string
    // on the canvas hardcoded in English, on the state users see most.
    const expectedLabel = i18n
      .t("library.pendingStatus.analyzing")
      .toUpperCase();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === expectedLabel,
      ),
    ).toBe(true);
    expect(
      context.drawImage as ReturnType<typeof vi.fn>,
    ).not.toHaveBeenCalled();
  });

  // Paso 08 del plan de feedback de testers: una pista cuyo audio falta tiene
  // que notarse EN LA SESION, no solo en una pantalla que nadie abre.
  // Reproducir y encontrarse un silencio sin explicacion es lo peor que puede
  // pasar cinco minutos antes de tocar.
  it("marca en el propio clip que le falta el audio", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.clipsByTrack["track-1"] = [
      { ...snapshot.clipsByTrack["track-1"][0], isMissing: true },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    const expectedLabel = i18n
      .t("transport.missingMedia.clipBadge")
      .toUpperCase();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === expectedLabel,
      ),
    ).toBe(true);
  });

  it("no marca nada cuando el audio esta donde tiene que estar", () => {
    const context = createContextSpy();

    drawTrackClipsLayer(context, createSnapshot(true), viewport);

    const missingLabel = i18n
      .t("transport.missingMedia.clipBadge")
      .toUpperCase();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === missingLabel,
      ),
    ).toBe(false);
  });

  it("renders the pending import label for optimistic clips", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(false);
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        isPending: true,
        pendingStatus: "importing",
        waveformStatus: "pending",
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    const expectedLabel = i18n.t("library.pendingStatus.importing").toUpperCase();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === expectedLabel,
      ),
    ).toBe(true);
  });

  it("renders waveform tiles once analysis is ready", () => {
    const context = createContextSpy();

    drawTrackClipsLayer(context, createSnapshot(true), viewport);

    expect(context.drawImage as ReturnType<typeof vi.fn>).toHaveBeenCalled();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === "ANALYZING...",
      ),
    ).toBe(false);
  });

  // Equipo rápido y zoom por debajo del detalle nativo: la onda se pinta en
  // directo a resolución real (nítida en un iPhone, DPR 3), sin pedir tiles.
  it("pinta en directo, sin tiles, cuando el equipo es rápido", () => {
    sketchCalls.length = 0;
    waveformTileRequests.length = 0;
    detailThreshold.pixelsPerSecond = Number.POSITIVE_INFINITY;
    try {
      const context = createContextSpy();
      drawTrackClipsLayer(context, createSnapshot(true), viewport);
      expect(waveformTileRequests).toHaveLength(0);
      expect(sketchCalls.length).toBeGreaterThan(0);
      // Igual de oscura que un tile y una columna por px.
      expect(sketchCalls[0].opacity).toBe(0.72);
      expect(sketchCalls[0].maxBuckets).toBeGreaterThan(0);
    } finally {
      detailThreshold.pixelsPerSecond = 0;
    }
  });

  // Un resumen parcial (fichero aún analizándose) trae picos reales hasta
  // `analyzedSeconds` y relleno a cero después. Pintarlo entero como
  // "ANALIZANDO" era lo que hacía que un análisis lento se leyera como que la
  // app se ha quedado colgada: el trabajo avanzaba y la UI no lo enseñaba.
  it("pinta la onda ya analizada y sombrea solo el tramo que falta", () => {
    sketchCalls.length = 0;
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.waveformCache["audio/lead.wav"] = {
      ...snapshot.waveformCache["audio/lead.wav"],
      analyzedSeconds: 5,
    };
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        waveformStatus: "analyzing",
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    // La parte analizada se dibuja de verdad, y solo hasta donde llega
    // (5 s de 45 s = 1/9 del clip).
    expect(sketchCalls).toHaveLength(1);
    expect(sketchCalls[0].fromRatio).toBe(0);
    expect(sketchCalls[0].toRatio).toBeCloseTo(5 / 45, 6);
    // ...y el marcador de "pendiente" empieza justo donde acaba (5 s a 120 px/s)
    // en vez de cubrir el clip entero.
    const placeholderRects = (
      context.fillRect as ReturnType<typeof vi.fn>
    ).mock.calls;
    expect(placeholderRects).toContainEqual([600, 0, 600, 80]);
    expect(
      placeholderRects.some(([x, , width]) => x === 0 && width === 1200),
    ).toBe(false);
  });

  // Un parcial cambia varias veces por segundo. Si pasara por la cache de
  // tiles, cada actualizacion invalidaria el clip entero mas rapido de lo que
  // se puede rasterizar y lo que se veria seria el boceto de respaldo
  // parpadeando: el mismo artefacto que mover el zoom a lo bruto.
  it("no mete los resúmenes parciales por la caché de tiles", () => {
    waveformTileRequests.length = 0;
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.waveformCache["audio/lead.wav"] = {
      ...snapshot.waveformCache["audio/lead.wav"],
      analyzedSeconds: 20,
    };

    drawTrackClipsLayer(context, snapshot, viewport);

    expect(waveformTileRequests).toHaveLength(0);
    expect(context.drawImage as ReturnType<typeof vi.fn>).not.toHaveBeenCalled();
  });

  // Y en cuanto el analisis termina se vuelve a los tiles, que son los que dan
  // la definicion buena.
  it("vuelve a la caché de tiles cuando el resumen ya está completo", () => {
    waveformTileRequests.length = 0;
    const context = createContextSpy();

    drawTrackClipsLayer(context, createSnapshot(true), viewport);

    expect(waveformTileRequests.length).toBeGreaterThan(0);
    expect(context.drawImage as ReturnType<typeof vi.fn>).toHaveBeenCalled();
  });

  // Un clip con warp se DIBUJA sobre su longitud en la línea de tiempo, pero
  // los picos van indexados por tiempo de FUENTE. Situar el borde multiplicando
  // segundos por el zoom lo colocaba mal justo en los clips donde los dos
  // relojes no coinciden.
  it("sitúa el borde de lo analizado por fracción del clip, no por segundos", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.waveformCache["audio/lead.wav"] = {
      ...snapshot.waveformCache["audio/lead.wav"],
      analyzedSeconds: 5,
    };
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        // 45 s de fuente comprimidos en 22,5 s de línea de tiempo (warp 2x).
        durationSeconds: 22.5,
        sourceWindowDurationSeconds: 45,
        sourceDurationSeconds: 45,
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    // 5/45 del ancho dibujado (22,5 s x 120 px/s = 2700 px) = 300 px.
    // Por segundos habrían salido 600 px: el doble de lejos.
    const placeholderRects = (
      context.fillRect as ReturnType<typeof vi.fn>
    ).mock.calls;
    expect(placeholderRects.some(([x]) => x === 300)).toBe(true);
  });

  // Con la onda ya creciendo, la banda sombreada basta: repetir el cartel
  // encima sólo tapa aquello que describe.
  it("no repite el cartel sobre la onda que ya se está pintando", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.waveformCache["audio/lead.wav"] = {
      ...snapshot.waveformCache["audio/lead.wav"],
      analyzedSeconds: 5,
    };
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        waveformStatus: "analyzing",
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    const analyzingLabel = i18n
      .t("library.pendingStatus.analyzing")
      .toUpperCase();
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === analyzingLabel,
      ),
    ).toBe(false);
  });

  it("vuelve al marcador de clip completo mientras no hay ningún pico", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(false);
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        waveformStatus: "analyzing",
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    expect(
      (context.fillRect as ReturnType<typeof vi.fn>).mock.calls,
    ).toContainEqual([0, 0, 1200, 80]);
  });

  it("elige la generación de onda desde el zoom visible, no desde el commit diferido", () => {
    waveformTileRequests.length = 0;
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.pixelsPerSecond = 120;
    snapshot.zoomLevel = 180;

    drawTrackClipsLayer(context, snapshot, viewport);

    expect(waveformTileRequests[0]?.pixelsPerSecond).toBe(180);
  });

  it("labels clips from their file name instead of the destination track", () => {
    const context = createContextSpy();
    const snapshot = createSnapshot(true);
    snapshot.clipsByTrack["track-1"] = [
      {
        ...snapshot.clipsByTrack["track-1"][0],
        filePath: "audio/metronomo.wav",
        waveformKey: "audio/lead.wav",
      },
    ];

    drawTrackClipsLayer(context, snapshot, viewport);

    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === "Metronomo",
      ),
    ).toBe(true);
    expect(
      (context.fillText as ReturnType<typeof vi.fn>).mock.calls.some(
        ([text]) => text === "Lead",
      ),
    ).toBe(false);
  });

  it("paints the folder row opaque and full-bleed", () => {
    // The folder band used to be a `${color}33` tint (20% alpha) inset by 8px
    // on each side, so the timeline grid ran through the row and the band
    // stopped short of the timeline edges.
    const fills: string[] = [];
    const fillRects: number[][] = [];
    let fillStyle = "";
    const context = {
      save: vi.fn(),
      restore: vi.fn(),
      clearRect: vi.fn(),
      fillRect: vi.fn((...args: number[]) => {
        fills.push(fillStyle);
        fillRects.push(args);
      }),
      beginPath: vi.fn(),
      roundRect: vi.fn(),
      clip: vi.fn(),
      fillText: vi.fn(),
      stroke: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      drawImage: vi.fn(),
      rect: vi.fn(),
      fill: vi.fn(() => fills.push(fillStyle)),
      measureText: (text: string) => ({ width: text.length * 6 }),
      set fillStyle(value: string) {
        fillStyle = value;
      },
      get fillStyle() {
        return fillStyle;
      },
      set strokeStyle(_value: string) {},
      set lineWidth(_value: number) {},
      set font(_value: string) {},
      set textAlign(_value: string) {},
      set textBaseline(_value: string) {},
    } as unknown as CanvasRenderingContext2D;

    const snapshot = createSnapshot(false);
    const folder = {
      id: "folder-1",
      name: "Banda",
      kind: "folder" as const,
      parentTrackId: null,
      depth: 0,
      hasChildren: true,
      volume: 1,
      pan: 0,
      muted: false,
      solo: false,
      audioTo: "master",
      transposeEnabled: false,
      color: "#ff5555",
    };
    snapshot.visibleTracks = [folder];
    snapshot.song.tracks = [
      folder,
      { ...snapshot.song.tracks[0], parentTrackId: "folder-1" },
    ];
    snapshot.clipsByTrack = {};
    syncRowLayout(snapshot);
    // Bars present so the faint grid hint drawn over the band is exercised.
    snapshot.timelineGrid.bars = [0, 2, 4];

    drawTrackClipsLayer(context, snapshot, viewport);

    // Every fill is opaque — an `rgb(...)` blend or a plain 6-digit hex, but
    // never an `rgba(...)` or an 8-digit `#rrggbbaa` that the grid shows through.
    expect(fills.length).toBeGreaterThan(0);
    expect(
      fills.every(
        (style) =>
          style.startsWith("rgb(") || /^#[0-9a-f]{6}$/i.test(style),
      ),
    ).toBe(true);

    // ...and spanning the full canvas width, not inset from the edges.
    const band = fillRects.find(
      ([rectX, , rectWidth]) => rectX === 0 && rectWidth === snapshot.width,
    );
    expect(band).toBeDefined();

    // A solid accent ribbon in the raw folder colour anchors the row to the
    // header's swatch; a pre-blended tint alone does not read as that colour.
    expect(fills).toContain(folder.color);
    const ribbon = fillRects.find(([, , rectWidth]) => rectWidth === 3);
    expect(ribbon).toBeDefined();
    expect(ribbon?.[0]).toBe(0);

    // The folder's own name leads the caption, so a collapsed folder stays
    // identifiable without looking back at the header column.
    const captions = (context.fillText as ReturnType<typeof vi.fn>).mock.calls
      .map(([text]) => text)
      .filter((text): text is string => typeof text === "string");
    expect(captions).toContain("Banda");

    // ...and the child count still reaches the caption alongside it.
    expect(captions.some((text) => text.includes("1"))).toBe(true);
  });

  describe("folder caption type scale", () => {
    it("never shrinks below the size the caption had before it scaled", () => {
      // The whole point of the floor: the thinnest possible row must stay at
      // least as readable as it is today, so the scale can only ever add size.
      for (let height = TRACK_HEIGHT_MIN; height <= TRACK_HEIGHT_MAX; height += 1) {
        const { namePx, countPx } = folderCaptionFontSizes(height);
        expect(namePx).toBeGreaterThanOrEqual(11);
        expect(countPx).toBeGreaterThanOrEqual(10);
      }
    });

    it("grows the name as the row gets taller", () => {
      const min = folderCaptionFontSizes(TRACK_HEIGHT_MIN);
      const max = folderCaptionFontSizes(TRACK_HEIGHT_MAX);
      expect(max.namePx).toBeGreaterThan(min.namePx);
      expect(max.countPx).toBeGreaterThan(min.countPx);
    });

    it("keeps the count subordinate to the name at every row height", () => {
      for (let height = TRACK_HEIGHT_MIN; height <= TRACK_HEIGHT_MAX; height += 1) {
        const { namePx, countPx } = folderCaptionFontSizes(height);
        expect(countPx).toBeLessThan(namePx);
      }
    });

    it("never lets the caption outgrow the row it sits in", () => {
      // A glyph taller than its band would bleed into the neighbouring lanes.
      for (let height = TRACK_HEIGHT_MIN; height <= TRACK_HEIGHT_MAX; height += 1) {
        const { namePx } = folderCaptionFontSizes(height);
        expect(namePx).toBeLessThanOrEqual(height);
      }
    });

    it("is monotonic and clamped outside the interpolation range", () => {
      let previous = 0;
      for (let height = 0; height <= 400; height += 1) {
        const { namePx } = folderCaptionFontSizes(height);
        expect(namePx).toBeGreaterThanOrEqual(previous);
        previous = namePx;
      }
      // Clamped at both ends rather than extrapolating off the scale.
      expect(folderCaptionFontSizes(0).namePx).toBe(11);
      expect(folderCaptionFontSizes(1000).namePx).toBe(19);
    });
  });

  it("falls back to the child count when the folder has no name", () => {
    let fillStyle = "";
    const context = {
      save: vi.fn(),
      restore: vi.fn(),
      clearRect: vi.fn(),
      fillRect: vi.fn(),
      beginPath: vi.fn(),
      roundRect: vi.fn(),
      clip: vi.fn(),
      fillText: vi.fn(),
      stroke: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      drawImage: vi.fn(),
      rect: vi.fn(),
      fill: vi.fn(),
      measureText: (text: string) => ({ width: text.length * 6 }),
      set fillStyle(value: string) {
        fillStyle = value;
      },
      get fillStyle() {
        return fillStyle;
      },
      set strokeStyle(_value: string) {},
      set lineWidth(_value: number) {},
      set font(_value: string) {},
      set textAlign(_value: string) {},
      set textBaseline(_value: string) {},
    } as unknown as CanvasRenderingContext2D;

    const snapshot = createSnapshot(false);
    const folder = {
      id: "folder-1",
      name: "   ",
      kind: "folder" as const,
      parentTrackId: null,
      depth: 0,
      hasChildren: false,
      volume: 1,
      pan: 0,
      muted: false,
      solo: false,
      audioTo: "master",
      transposeEnabled: false,
      color: "#ff5555",
    };
    snapshot.visibleTracks = [folder];
    snapshot.song.tracks = [folder];
    snapshot.clipsByTrack = {};
    syncRowLayout(snapshot);

    drawTrackClipsLayer(context, snapshot, viewport);

    // A blank name must not leave the row captionless.
    const captions = (context.fillText as ReturnType<typeof vi.fn>).mock.calls
      .map(([text]) => text)
      .filter((text): text is string => typeof text === "string");
    expect(captions.length).toBeGreaterThan(0);
    expect(captions.every((text) => text.trim().length > 0)).toBe(true);
  });
});
