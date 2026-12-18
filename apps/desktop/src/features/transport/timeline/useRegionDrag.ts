import { useLayoutEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";

import type { SongRegionSummary, SongView } from "../desktopApi";
import type { TimelineClipSummary } from "../library/pendingAudioImports";
import {
  getElementScaleX,
  getTimelineWorkspaceEndSeconds,
  snapToTimelineBar,
} from "./timelineMath";
import { snapToTimelineGrid } from "./useTimelineGrid";
import { clampRegionResizeEdge, regionResizeBounds } from "./regionResize";
import { buildSongTempoRegions } from "@libretracks/shared/models";
import {
  applyRegionHotspotBounds,
} from "./regionHotspotBounds";
import { reorderedSongLayout, songDragReorderIndex } from "./songDropReorder";
import { songMoveMinStart } from "../crossfade/crossfadeWindows";
import { applyCrossfadeDragPreview } from "../crossfade/CrossfadeDragPreview";
import { songDropOutcome } from "../crossfade/songDropOutcome";

/** Si el orden nuevo no llega (un error), la vista previa se deshace. */
const REORDER_SETTLE_FALLBACK_MS = 1500;
const REORDERING_BODY_CLASS = "lt-daw-song-reordering";

/**
 * Arrastre y redimensionado de las bandas de canción del ruler.
 *
 * Extraído de `TimelineCanvasPane` por dos razones, en este orden:
 *
 * 1. **Rendimiento.** El preview en vuelo pasó de `setState` por
 *    `pointermove` a escritura directa del estilo del elemento. Medido antes
 *    del cambio: 144 renders/segundo del panel entero mientras el puntero se
 *    mueve, uno por frame (docs/plans/completed/ui-performance/state/01.md). El
 *    arrastre de clips ya funcionaba así; los del ruler no.
 * 2. **Presupuesto de tamaño.** `TimelineCanvasPane.tsx` estaba a una línea de
 *    su límite y la regla del repo es extraer, no subir el número.
 *
 * La frontera es limpia: el bloque sólo tiene refs propias
 * (`regionResizeDragRef`, `regionMoveDragRef`, el registro de elementos) y
 * recibe el resto por parámetros.
 *
 * El long-press táctil se queda en el panel a propósito: vive dentro del JSX
 * del hotspot y necesita el menú contextual, así que su frontera está allí.
 */

export type RegionMoveDragState = {
  regionId: string;
  pointerId: number;
  pointerStartClientX: number;
  pointerScaleX: number;
  initialStartSeconds: number;
  initialEndSeconds: number;
  minStartSeconds: number;
  maxStartSeconds: number;
  previewStartSeconds: number;
  previewEndSeconds: number;
};

export type RegionDragDeps = {
  song: SongView | null;
  /** Píxeles por segundo CONFIRMADOS: la misma escala con la que React pinta
   *  la posición de reposo. El zoom en vuelo lo aplica el envoltorio del
   *  ruler con una sola transformación. */
  pixelsPerSecond: number;
  livePixelsPerSecondRef: { current: number };
  /** Clips por pista: el redimensionado se imanta a los bordes de los clips
   *  que la región contiene, para no dejar audio fuera de ninguna canción. */
  clipsByTrack: Record<string, TimelineClipSummary[]>;
  snapEnabled?: boolean;
  onRegionResizeCommit?: (
    regionId: string,
    startSeconds: number,
    endSeconds: number,
  ) => void;
  onRegionMoveCommit?: (regionId: string, deltaSeconds: number) => void;
  /** Soltar la canción dentro de otra la reordena en vez de moverla. */
  onRegionReorderCommit?: (regionId: string, targetIndex: number) => void;
};

export function useRegionDrag({
  song,
  pixelsPerSecond,
  livePixelsPerSecondRef,
  clipsByTrack,
  snapEnabled,
  onRegionResizeCommit,
  onRegionMoveCommit,
  onRegionReorderCommit,
}: RegionDragDeps) {
  // Local-only state for the in-flight resize. Backend is touched once on
  // pointer-up via onRegionResizeCommit; everything else is optimistic. Kept
  // in useRef + useState pair because the rAF-style move handler needs the
  // stable initial values via ref while React still has to re-render to
  // reflect the live preview width.
  type RegionResizeDrag = {
    regionId: string;
    edge: "start" | "end";
    pointerId: number;
    pointerStartClientX: number;
    pointerScaleX: number;
    initialStartSeconds: number;
    initialEndSeconds: number;
    minStartSeconds: number; // lower clamp for the moving edge (left neighbour end or 0)
    maxEndSeconds: number; // upper clamp for the moving edge (right neighbour start or duration)
    // Magnet bounds from the clips INSIDE the region: the region must not be
    // shrunk past the audio it contains, or the backend rejects it. End edge
    // can't go below the last clip's end; start edge can't go above the first
    // clip's start. null = no clips in the region (no clip constraint).
    clipFloorEndSeconds: number | null; // hard floor for the END edge
    clipCeilStartSeconds: number | null; // hard ceiling for the START edge
    previewStartSeconds: number;
    previewEndSeconds: number;
  };
  const regionResizeDragRef = useRef<RegionResizeDrag | null>(null);
  /** Banda DOM de cada región, para moverla sin re-renderizar. */
  const regionHotspotElements = useRef(new Map<string, HTMLButtonElement>());

  // Move drag (translate the entire song — region + clips + markers).
  // The math here is simpler than resize because the region's WIDTH
  // doesn't change; only its start moves and we just translate
  // everything inside by the same delta. The clamp comes from the
  // neighbour regions on either side: the moved song can't slide
  // into another song's range.
  type RegionMoveDrag = {
    regionId: string;
    pointerId: number;
    pointerStartClientX: number;
    pointerScaleX: number;
    initialStartSeconds: number;
    initialEndSeconds: number;
    // Clamps for the moving START seconds (so neighbour-end ≤ start
    // and start + duration ≤ next neighbour's start).
    minStartSeconds: number;
    maxStartSeconds: number;
    previewStartSeconds: number;
    previewEndSeconds: number;
    /** Posición final en la lista si soltar ahora reordena (ver
     *  `songDropReorder.ts`); null = movimiento normal. */
    reorderIndex: number | null;
    /** Rejilla del ajuste al soltar (sin los marcadores de la propia canción),
     *  calculada una vez por arrastre: ver `commitSnappedStart`. */
    commitTempoRegions?: ReturnType<typeof buildSongTempoRegions>;
  };
  const regionMoveDragRef = useRef<RegionMoveDrag | null>(null);

  /**
   * Devuelve la banda de la región a su posición de reposo (la del modelo).
   *
   * Hace falta porque la posición en vuelo se escribe imperativamente: si el
   * commit no llega a cambiar nada (un movimiento rechazado, un redimensionado
   * que acaba donde empezó), React re-renderiza con los MISMOS valores que ya
   * tenía y no vuelve a tocar el estilo — dejando la banda donde la soltó el
   * puntero. Restaurar aquí cierra ese hueco.
   */
  function restoreRegionHotspot(regionId: string) {
    const region = song?.regions.find((entry) => entry.id === regionId);
    const element = regionHotspotElements.current.get(regionId) ?? null;
    if (!region || !element) return;
    applyRegionHotspotBounds(
      element,
      region.startSeconds,
      region.endSeconds,
      pixelsPerSecond,
    );
  }

  // El inicio con el que se confirma el arrastre: re-ajusta a la rejilla de la
  // canción ANTERIOR (sin los marcadores de tempo y compás de la movida, que
  // viajan con ella y rejillarían el destino con su propio BPM) y acota a los
  // vecinos. Lo usan el soltar y la vista previa del crossfade, para que la
  // etiqueta diga exactamente lo que pasará. Shift no ajusta.
  function commitSnappedStart(drag: RegionMoveDrag, start: number, shiftKey: boolean) {
    if (!snapEnabled || shiftKey || !song) return start;
    if (!drag.commitTempoRegions) {
      const oldStart = drag.initialStartSeconds;
      const oldEnd = drag.initialEndSeconds;
      const insideMoved = (pos: number) => pos >= oldStart - 0.001 && pos < oldEnd;
      drag.commitTempoRegions = buildSongTempoRegions({
        ...song,
        tempoMarkers: song.tempoMarkers.filter((m) => !insideMoved(m.startSeconds)),
        timeSignatureMarkers: song.timeSignatureMarkers.filter((m) => !insideMoved(m.startSeconds)),
      });
    }
    const livePps = livePixelsPerSecondRef.current ?? pixelsPerSecond ?? 1;
    const snapped = snapToTimelineGrid(
      start,
      song.bpm,
      song.timeSignature,
      1,
      livePps,
      drag.commitTempoRegions,
    );
    return Math.max(drag.minStartSeconds, Math.min(snapped, drag.maxStartSeconds));
  }

  // Vista previa del crossfade al arrastrar una canción encima de la anterior
  // (ver crossfade/CrossfadeDragPreview.tsx). La pinta TimelineCanvasPane.
  const crossfadePreviewRef = useRef<HTMLDivElement | null>(null);
  const hideCrossfadePreview = () =>
    applyCrossfadeDragPreview(crossfadePreviewRef.current, null, 0, pixelsPerSecond);

  // Vista previa del reordenado: las demás bandas se colocan donde quedarán.
  // Escritura directa al DOM, como el resto del arrastre (sin setState).
  function previewReorder(draggedId: string, targetIndex: number | null) {
    if (!song) return;
    // Las bandas son casi invisibles (el canvas pinta la canción): mientras se
    // reordena se ven, con su nombre, y se deslizan a su sitio nuevo.
    document.body.classList.toggle(REORDERING_BODY_CLASS, targetIndex !== null);
    const layout =
      targetIndex === null ? null : reorderedSongLayout(song.regions, draggedId, targetIndex);
    for (const region of song.regions) {
      if (region.id === draggedId) continue;
      const placed = layout?.get(region.id);
      if (!placed) {
        restoreRegionHotspot(region.id);
        continue;
      }
      applyRegionHotspotBounds(
        regionHotspotElements.current.get(region.id) ?? null,
        placed.startSeconds,
        placed.endSeconds,
        pixelsPerSecond,
      );
    }
  }

  // Tras soltar un reordenado la vista previa se queda hasta que llega el
  // orden nuevo, para que las bandas no vuelvan un instante a su sitio viejo.
  const reorderSettlingRef = useRef<number | null>(null);
  const restoreAllRef = useRef<() => void>(() => {});
  restoreAllRef.current = () => {
    document.body.classList.remove(REORDERING_BODY_CLASS);
    for (const region of song?.regions ?? []) restoreRegionHotspot(region.id);
  };
  useLayoutEffect(() => {
    if (reorderSettlingRef.current === null) return;
    window.clearTimeout(reorderSettlingRef.current);
    reorderSettlingRef.current = null;
    restoreAllRef.current();
  }, [song]);

  function beginRegionResize(
    event: ReactPointerEvent<HTMLDivElement>,
    region: SongRegionSummary,
    edge: "start" | "end",
  ) {
    if (!song) return;
    event.preventDefault();
    event.stopPropagation();

    // Neighbours are hard walls and the song can't be trimmed past its own
    // audio. See ./regionResize, shared with Setlist's song settings.
    const bounds = regionResizeBounds(
      song.regions,
      region,
      Object.values(clipsByTrack).flat(),
      getTimelineWorkspaceEndSeconds(song.durationSeconds),
    );

    regionResizeDragRef.current = {
      regionId: region.id,
      edge,
      pointerId: event.pointerId,
      pointerStartClientX: event.clientX,
      pointerScaleX: getElementScaleX(
        event.currentTarget.getBoundingClientRect(),
        event.currentTarget.offsetWidth,
      ),
      ...bounds,
      previewStartSeconds: region.startSeconds,
      previewEndSeconds: region.endSeconds,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
    event.currentTarget.classList.add("is-active");
  }

  function updateRegionResize(event: ReactPointerEvent<HTMLDivElement>) {
    const drag = regionResizeDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId || !song) return;

    const effectivePixelsPerSecond =
      livePixelsPerSecondRef.current ?? pixelsPerSecond;
    if (effectivePixelsPerSecond <= 0) return;

    const deltaSeconds =
      (event.clientX - drag.pointerStartClientX) /
      drag.pointerScaleX /
      effectivePixelsPerSecond;

    let nextStart = drag.initialStartSeconds;
    let nextEnd = drag.initialEndSeconds;
    if (drag.edge === "start") {
      nextStart = drag.initialStartSeconds + deltaSeconds;
    } else {
      nextEnd = drag.initialEndSeconds + deltaSeconds;
    }

    // Los dos bordes NO se imantan igual, y la asimetria es deliberada.
    //
    // El borde DERECHO no re-fasea nada: alargar o recortar la cola solo
    // cambia donde acaba la cancion. Se imanta a la misma rejilla que el
    // usuario ve — `snapToTimelineGrid` da el pulso cuando sus lineas se
    // dibujan y degrada solo al compas cuando el zoom no da para mas
    // (MIN_BEAT_GRID_PIXELS) —, igual que mover la cancion, una marca o un
    // clip. Antes era siempre el compas: a 60 BPM, 4 segundos por escalon.
    //
    // El borde IZQUIERDO se queda en el compas. El motor reinicia la fase
    // del clic y su ACENTO en `max(song.start_frame, ultimo marcador)`
    // (`timing_segment_start`, metronome_renderer.cpp), mientras que la fase
    // de compas de la regla es acumulativa desde t=0. Encoger el inicio un
    // pulso pondria el acento del metronomo medio compas por delante de las
    // lineas de compas dibujadas (a 120/4-4, inicio 10 -> 10,5: el motor
    // acentua en 10,5 y 12,5; la regla pinta compas en 12 y 14). Para
    // liberar tambien este borde hay que reanclar la cuenta de compases en
    // el inicio de cada cancion, que es un cambio de la numeracion global.
    //
    // Shift salta el snap en ambos, la misma tecla que el resto de
    // arrastres del ruler (mover cancion, marcas, clips MIDI).
    const shouldSnap = Boolean(snapEnabled) && !event.shiftKey;
    if (shouldSnap) {
      const songBpm = song.bpm;
      const songTs = song.timeSignature;
      const tempoRegions = buildSongTempoRegions(song);
      if (drag.edge === "start") {
        nextStart = snapToTimelineBar(nextStart, songBpm, songTs, tempoRegions);
      } else {
        nextEnd = snapToTimelineGrid(
          nextEnd,
          songBpm,
          songTs,
          1,
          effectivePixelsPerSecond,
          tempoRegions,
        );
      }
    }

    // Clamp to neighbours, the song's own audio and the minimum duration.
    if (drag.edge === "start") {
      nextStart = clampRegionResizeEdge("start", nextStart, drag);
    } else {
      nextEnd = clampRegionResizeEdge("end", nextEnd, drag);
    }

    drag.previewStartSeconds = nextStart;
    drag.previewEndSeconds = nextEnd;
    applyRegionHotspotBounds(
      regionHotspotElements.current.get(drag.regionId) ?? null,
      nextStart,
      nextEnd,
      pixelsPerSecond,
    );
  }

  function endRegionResize(event: ReactPointerEvent<HTMLDivElement>) {
    const drag = regionResizeDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) return;

    event.currentTarget.classList.remove("is-active");
    try {
      event.currentTarget.releasePointerCapture(event.pointerId);
    } catch {
      // Pointer was already released by the browser; ignore.
    }

    const finalStart = drag.previewStartSeconds;
    const finalEnd = drag.previewEndSeconds;
    const changed =
      finalStart !== drag.initialStartSeconds ||
      finalEnd !== drag.initialEndSeconds;

    regionResizeDragRef.current = null;
    restoreRegionHotspot(drag.regionId);

    if (changed && onRegionResizeCommit) {
      onRegionResizeCommit(drag.regionId, finalStart, finalEnd);
    }
  }

  function beginRegionMove(
    event: ReactPointerEvent<HTMLElement>,
    region: SongRegionSummary,
  ) {
    if (!song) return;
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();

    // Dentro de un medley puede montarse sobre la anterior (crossfade); si
    // ya lo estaba, el límite NO es el final de la anterior (saltaba N s).
    const minStart = Math.min(songMoveMinStart(region, song.regions), region.startSeconds);
    // No upper bound: moving right is always allowed. The backend
    // cascade-pushes any region that would overlap, and the user is
    // free to extend the project past its current end.
    const maxStart = Number.POSITIVE_INFINITY;

    regionMoveDragRef.current = {
      regionId: region.id,
      pointerId: event.pointerId,
      pointerStartClientX: event.clientX,
      pointerScaleX: getElementScaleX(
        event.currentTarget.getBoundingClientRect(),
        event.currentTarget.offsetWidth,
      ),
      initialStartSeconds: region.startSeconds,
      initialEndSeconds: region.endSeconds,
      minStartSeconds: minStart,
      maxStartSeconds: Math.max(minStart, maxStart),
      previewStartSeconds: region.startSeconds,
      previewEndSeconds: region.endSeconds,
      reorderIndex: null,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
    event.currentTarget.classList.add("is-moving");
  }

  function updateRegionMove(event: ReactPointerEvent<HTMLElement>) {
    const drag = regionMoveDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId || !song) return;

    const effectivePixelsPerSecond =
      livePixelsPerSecondRef.current ?? pixelsPerSecond;
    if (effectivePixelsPerSecond <= 0) return;

    const rawDelta =
      (event.clientX - drag.pointerStartClientX) /
      drag.pointerScaleX /
      effectivePixelsPerSecond;
    let nextStart = drag.initialStartSeconds + rawDelta;

    // Visual snap during the drag uses the FULL song grid (the moved
    // region's own tempo markers included). This makes the preview
    // land on the SAME visible grid lines the user sees on screen.
    // The commit-time logic in endRegionMove re-snaps using the
    // previous region's grid, which is what actually matters for
    // the final landing position. Holding Shift bypasses snap.
    const shouldSnap = Boolean(snapEnabled) && !event.shiftKey;
    if (shouldSnap) {
      nextStart = snapToTimelineGrid(
        nextStart,
        song.bpm,
        song.timeSignature,
        1,
        effectivePixelsPerSecond,
        buildSongTempoRegions(song),
      );
    }

    // Passing another song's center reorders: the band then follows the
    // pointer over the neighbours, and they show where they will land.
    const reorderIndex = onRegionReorderCommit
      ? songDragReorderIndex(song.regions, drag.regionId, nextStart)
      : null;
    if (reorderIndex !== drag.reorderIndex) {
      drag.reorderIndex = reorderIndex;
      previewReorder(drag.regionId, reorderIndex);
    }

    // Clamp to neighbour bounds — no overlap with adjacent songs.
    if (drag.reorderIndex === null) nextStart = Math.max(
      drag.minStartSeconds,
      Math.min(nextStart, drag.maxStartSeconds),
    );

    const duration = drag.initialEndSeconds - drag.initialStartSeconds;
    const nextEnd = nextStart + duration;

    drag.previewStartSeconds = nextStart;
    drag.previewEndSeconds = nextEnd;
    applyRegionHotspotBounds(
      regionHotspotElements.current.get(drag.regionId) ?? null,
      nextStart,
      nextEnd,
      pixelsPerSecond,
    );
    const landing =
      drag.reorderIndex === null ? commitSnappedStart(drag, nextStart, event.shiftKey) : nextStart;
    applyCrossfadeDragPreview(
      crossfadePreviewRef.current,
      drag.reorderIndex === null ? songDropOutcome(song.regions, drag.regionId, landing) : null,
      landing,
      pixelsPerSecond,
    );
  }

  function endRegionMove(event: ReactPointerEvent<HTMLElement>) {
    const drag = regionMoveDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) return;

    event.currentTarget.classList.remove("is-moving");
    try {
      event.currentTarget.releasePointerCapture(event.pointerId);
    } catch {
      // Pointer was already released — ignore.
    }
    hideCrossfadePreview();

    if (drag.reorderIndex !== null) {
      regionMoveDragRef.current = null;
      if (event.type === "pointercancel" || !onRegionReorderCommit || !song) {
        restoreAllRef.current();
        return;
      }
      // The dragged band drops into its slot and everything waits there.
      const placed = reorderedSongLayout(song.regions, drag.regionId, drag.reorderIndex).get(
        drag.regionId,
      );
      if (placed) {
        applyRegionHotspotBounds(
          event.currentTarget,
          placed.startSeconds,
          placed.endSeconds,
          pixelsPerSecond,
        );
      }
      if (reorderSettlingRef.current !== null) window.clearTimeout(reorderSettlingRef.current);
      reorderSettlingRef.current = window.setTimeout(() => {
        reorderSettlingRef.current = null;
        restoreAllRef.current();
      }, REORDER_SETTLE_FALLBACK_MS);
      onRegionReorderCommit(drag.regionId, drag.reorderIndex);
      return;
    }

    // On commit, re-snap using the PREVIOUS region's grid (with the
    // moved region's tempo markers filtered out, since they travel
    // with the region and would otherwise grid the destination zone
    // with the moved region's own BPM). This is what makes the
    // final landing align with the destination's bars/beats. Shift
    // bypasses snap entirely.
    const finalStart = commitSnappedStart(drag, drag.previewStartSeconds, event.shiftKey);
    const finalDelta = finalStart - drag.initialStartSeconds;
    regionMoveDragRef.current = null;
    restoreRegionHotspot(drag.regionId);

    if (Math.abs(finalDelta) > 1e-6 && onRegionMoveCommit) {
      onRegionMoveCommit(drag.regionId, finalDelta);
    }
  }
  return {
    /** Registra la banda DOM de una región para poder moverla sin render. */
    registerRegionHotspot(
      regionId: string,
      element: HTMLButtonElement | null,
    ) {
      if (element) {
        regionHotspotElements.current.set(regionId, element);
      } else {
        regionHotspotElements.current.delete(regionId);
      }
    },
    restoreRegionHotspot,
    regionMoveDragRef,
    crossfadePreviewRef,
    hideCrossfadePreview,
    beginRegionResize,
    updateRegionResize,
    endRegionResize,
    beginRegionMove,
    updateRegionMove,
    endRegionMove,
  };
}
