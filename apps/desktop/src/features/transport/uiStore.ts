import { create } from "zustand";
import { subscribeWithSelector } from "zustand/middleware";
import { recordProductEvent } from "../telemetry/telemetry";
import { readStoredDefaultViewMode } from "./defaultViewMode";
import type { RulerMarkerRef } from "@libretracks/shared/desktopApi";

export type GlobalJumpMode = "immediate" | "after_bars" | "next_marker" | "next_section" | "next_cue";
export type SongJumpTrigger =
  | "immediate"
  | "region_end"
  | "after_bars"
  | "next_marker"
  | "next_section"
  | "next_cue";
export type SongTransitionMode = "instant" | "fade_out";
export type VampMode = "section" | "section_marker" | "cue" | "bars";

/** Top-level view mode: linear DAW, song-grid Compact, or stage-ready Live. */
export type ViewMode = "daw" | "setlist" | "compact" | "live";

/** Tab order of the views; Shift+Tab walks it backwards. */
export const VIEW_MODE_CYCLE: readonly ViewMode[] = [
  "daw",
  "setlist",
  "compact",
  "live",
];

export const TIMELINE_DEFAULT_ZOOM_LEVEL = 7;
export const TIMELINE_DEFAULT_TRACK_HEIGHT = 76;
export const TIMELINE_DEFAULT_SNAP_ENABLED = true;
export const TIMELINE_DEFAULT_FOLLOW_PLAYHEAD_ENABLED = false;
export const DEFAULT_VIEW_MODE: ViewMode = "daw";

/**
 * Toda seleccion nueva apaga las demas. Vive en una constante porque son ya
 * seis campos y en ocho sitios: olvidar uno significa que la barra tactil
 * ensena las acciones de algo que el usuario dejo de tener seleccionado hace
 * rato.
 */
/** A MIDI clip or an automation cue picked with Ctrl/Cmd+click (a plain click
 * opens its editor). */
export type TimelineItemRef = { kind: "midi" | "cue"; id: string };

const EMPTY_SELECTION = {
  selectedTrackIds: [] as string[],
  selectedClipId: null as string | null,
  selectedClipIds: [] as string[],
  selectedSectionId: null as string | null,
  selectedTempoMarkerId: null as string | null,
  selectedTimeSignatureMarkerId: null as string | null,
  selectedMarkers: [] as RulerMarkerRef[],
  selectedTimelineItems: [] as TimelineItemRef[],
};

const CLEAR_RULER_MARKERS = {
  selectedTempoMarkerId: null as string | null,
  selectedTimeSignatureMarkerId: null as string | null,
  selectedMarkers: [] as RulerMarkerRef[],
  selectedTimelineItems: [] as TimelineItemRef[],
};

/**
 * Las marcas seleccionadas, de cualquier tipo.
 *
 * Con UNA marca la verdad siguen siendo los campos sueltos de siempre
 * (`selectedSectionId`, `selectedTempoMarkerId`, ...), que es lo que lee todo
 * el codigo de antes; `selectedMarkers` solo se llena con una seleccion
 * multiple. Leer siempre por aqui evita tener que mirar los dos sitios.
 */
export function selectedRulerMarkers(state: {
  selectedMarkers: RulerMarkerRef[];
  selectedSectionId: string | null;
  selectedTempoMarkerId: string | null;
  selectedTimeSignatureMarkerId: string | null;
}): RulerMarkerRef[] {
  if (state.selectedMarkers.length > 0) return state.selectedMarkers;
  if (state.selectedSectionId) return [{ kind: "section", id: state.selectedSectionId }];
  if (state.selectedTempoMarkerId) return [{ kind: "tempo", id: state.selectedTempoMarkerId }];
  if (state.selectedTimeSignatureMarkerId) {
    return [{ kind: "timeSignature", id: state.selectedTimeSignatureMarkerId }];
  }
  return [];
}

function sameMarker(a: RulerMarkerRef, b: RulerMarkerRef) {
  return a.kind === b.kind && a.id === b.id;
}

/** Una seleccion de marcas como campos del store: con una sola, los campos
 * sueltos de siempre; con varias, la lista. */
function markerSelectionFields(markers: RulerMarkerRef[]) {
  if (markers.length === 1) {
    const [only] = markers;
    return {
      ...EMPTY_SELECTION,
      selectedSectionId: only.kind === "section" ? only.id : null,
      selectedTempoMarkerId: only.kind === "tempo" ? only.id : null,
      selectedTimeSignatureMarkerId:
        only.kind === "timeSignature" ? only.id : null,
    };
  }
  return { ...EMPTY_SELECTION, selectedMarkers: markers };
}

/**
 * La altura global de las pistas es una preferencia de la instalación, como el
 * zoom de la interfaz: se guarda en localStorage para que sobreviva a cerrar y
 * abrir la app. Las alturas por pista ya viajan en el proyecto (offsets).
 */
const TRACK_HEIGHT_STORAGE_KEY = "lt.timeline.trackHeight";

function readStoredTrackHeight(): number {
  try {
    const raw = window.localStorage.getItem(TRACK_HEIGHT_STORAGE_KEY);
    if (raw === null) return TIMELINE_DEFAULT_TRACK_HEIGHT;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) && parsed > 0
      ? parsed
      : TIMELINE_DEFAULT_TRACK_HEIGHT;
  } catch {
    return TIMELINE_DEFAULT_TRACK_HEIGHT;
  }
}

function storeTrackHeight(trackHeight: number): void {
  try {
    window.localStorage.setItem(TRACK_HEIGHT_STORAGE_KEY, String(trackHeight));
  } catch {
    // Sin almacenamiento (modo privado, cuota): la altura vale para esta sesión.
  }
}

function readPitchLaneVisible(): boolean {
  try { return window.localStorage.getItem("lt-pitch-lane-visible") === "true"; }
  catch { return false; }
}

function readTempoLaneVisible(): boolean {
  try { return window.localStorage.getItem("lt-tempo-lane-visible") === "true"; }
  catch { return false; }
}

function readNavigationCollapsed(): boolean {
  try { return window.localStorage.getItem("lt-navigation-collapsed") === "true"; }
  catch { return false; }
}

function stepViewMode(current: ViewMode, step: 1 | -1): ViewMode {
  const index = VIEW_MODE_CYCLE.indexOf(current);
  const length = VIEW_MODE_CYCLE.length;
  return VIEW_MODE_CYCLE[(index + step + length) % length];
}

type TimelineUIState = {
  navigationCollapsed: boolean;
  /** Modo enfoque del Setlist: oculta las barras superiores para ver solo lo esencial en directo. Solo de sesión. */
  focusMode: boolean;
  setFocusMode: (focusMode: boolean) => void;
  /** Carril de automatización de tempo (como la envolvente de Ableton) en la
   * vista principal. Preferencia de este equipo. */
  tempoLaneVisible: boolean;
  setTempoLaneVisible: (visible: boolean) => void;
  /** Carril de tono (transposición por semitonos) en la vista principal. */
  pitchLaneVisible: boolean;
  setPitchLaneVisible: (visible: boolean) => void;
  toggleNavigation: () => void;
  cameraX: number;
  zoomLevel: number;
  trackHeight: number;
  selectedTrackIds: string[];
  selectedClipId: string | null;
  selectedClipIds: string[];
  selectedSectionId: string | null;
  /** Marcas de la regla inferior. Sólo las selecciona la app móvil, donde son
   * la puerta a sus acciones; en escritorio siguen yendo por clic derecho. */
  selectedTempoMarkerId: string | null;
  selectedTimeSignatureMarkerId: string | null;
  /** Seleccion MULTIPLE de marcas de la regla (de cualquier tipo). Vacia con
   * una sola: ver `selectedRulerMarkers`. */
  selectedMarkers: RulerMarkerRef[];
  /** Desde donde cuenta Shift+clic: la ultima marca elegida sola o con Ctrl. */
  markerSelectionAnchor: RulerMarkerRef | null;
  /** MIDI clips and automation cues selected with Ctrl/Cmd+click. */
  selectedTimelineItems: TimelineItemRef[];
  /** Where Shift+click counts from: the last item picked. */
  timelineItemAnchor: TimelineItemRef | null;
  snapEnabled: boolean;
  followPlayheadEnabled: boolean;
  /** DAW: keep the tracks of the song under the playhead scrolled to the top
   * of the track list (see hooks/useFollowSongTracks). */
  followSongTracksEnabled: boolean;
  midiLearnMode: string | null;
  trackReorderMode: boolean;
  /** Marca cuya posición se está corrigiendo a mano; null con el editor cerrado. */
  markerPositionEditorId: string | null;
  /** Móvil: pista cuya fila está desplegada con sus controles; null si ninguna. */
  expandedTrackId: string | null;
  /**
   * Móvil: el panel de mezcla que abre la barra de la selección.
   *
   * Vive aquí y no en la barra porque es EXCLUYENTE con la fila desplegada de
   * una cabecera: son el mismo panel: con una sola pista seleccionada salían
   * los dos, uno debajo del otro.
   */
  selectionMixOpen: boolean;
  /**
   * Móvil: selección por área. Un dedo dibuja un recuadro (en las cabeceras
   * coge pistas; en los carriles, clips) y los toques sueltos SUMAN o quitan en
   * vez de reemplazar. Con un dedo no hay Ctrl ni Shift que mantener: sin esto
   * juntar varias pistas era tocarlas una a una. Ver mobile/areaSelection.ts.
   */
  areaSelectMode: boolean;
  viewMode: ViewMode;
  /** Where «‹ Back» in the DAW goes (Setlist's «Open in the DAW»). Any other
   * change of view clears it. */
  returnViewMode: ViewMode | null;
  setReturnViewMode: (mode: ViewMode | null) => void;
  setViewMode: (mode: ViewMode) => void;
  toggleViewMode: () => void;
  toggleViewModeBackward: () => void;
  setCameraX: (cameraX: number) => void;
  setZoomLevel: (zoomLevel: number | ((currentZoomLevel: number) => number)) => void;
  setTrackHeight: (trackHeight: number | ((currentTrackHeight: number) => number)) => void;
  setSelectedTrackIds: (trackIds: string[]) => void;
  setSelectedClipId: (clipId: string | null) => void;
  setSelectedClipIds: (clipIds: string[]) => void;
  toggleClipSelection: (clipId: string) => void;
  setSelectedSectionId: (sectionId: string | null) => void;
  selectTempoMarker: (markerId: string | null) => void;
  selectTimeSignatureMarker: (markerId: string | null) => void;
  /** Sustituye la seleccion por estas marcas. `anchor` fija desde donde cuenta
   * el siguiente Shift+clic; sin el, se queda el que habia. */
  setSelectedMarkers: (markers: RulerMarkerRef[], anchor?: RulerMarkerRef) => void;
  /** Ctrl+clic: pone o quita una marca, y pasa a ser el ancla. */
  toggleMarkerSelection: (marker: RulerMarkerRef) => void;
  /** Ctrl/Cmd+click on a MIDI clip or cue: adds or removes it. */
  toggleTimelineItemSelection: (item: TimelineItemRef) => void;
  setSelectedTimelineItems: (items: TimelineItemRef[]) => void;
  /** Shift+click: `range` (anchor..clicked, worked out by the caller) joins
   * the selection; the anchor stays. */
  extendTimelineItemSelection: (range: TimelineItemRef[]) => void;
  clearSelection: () => void;
  clearSelectionIfAny: () => void;
  selectTrack: (trackIds: string[]) => void;
  selectClip: (clipId: string | null, trackId?: string | null) => void;
  selectSection: (sectionId: string | null) => void;
  setSnapEnabled: (enabled: boolean | ((currentSnapEnabled: boolean) => boolean)) => void;
  toggleSnapEnabled: () => void;
  setFollowPlayheadEnabled: (
    enabled: boolean | ((currentFollowPlayheadEnabled: boolean) => boolean),
  ) => void;
  toggleFollowPlayheadEnabled: () => void;
  toggleFollowSongTracksEnabled: () => void;
  setMidiLearnMode: (midiLearnMode: string | null) => void;
  setTrackReorderMode: (enabled: boolean) => void;
  toggleTrackReorderMode: () => void;
  setMarkerPositionEditorId: (markerId: string | null) => void;
  toggleExpandedTrackId: (trackId: string) => void;
  setAreaSelectMode: (enabled: boolean) => void;
  toggleTrackSelection: (trackId: string) => void;
  setExpandedTrackId: (trackId: string | null) => void;
  setSelectionMixOpen: (open: boolean) => void;
  /**
   * La pantalla de "archivos que faltan" está abierta.
   *
   * Vive en el store y no en `TransportPanelContent` para no añadirle estado
   * (regla 8 del plan de feedback de testers): el monolito sólo lee el
   * selector y pinta el componente.
   */
  missingMediaOpen: boolean;
  setMissingMediaOpen: (open: boolean) => void;
};

export const useTimelineUIStore = create<TimelineUIState>()(
  subscribeWithSelector((set, get) => ({
    navigationCollapsed: readNavigationCollapsed(),
    tempoLaneVisible: readTempoLaneVisible(),
    pitchLaneVisible: readPitchLaneVisible(),
    setPitchLaneVisible: (pitchLaneVisible) => {
      set({ pitchLaneVisible });
      try { window.localStorage.setItem("lt-pitch-lane-visible", String(pitchLaneVisible)); }
      catch {}
    },
    setTempoLaneVisible: (tempoLaneVisible) => {
      set({ tempoLaneVisible });
      try { window.localStorage.setItem("lt-tempo-lane-visible", String(tempoLaneVisible)); }
      catch {}
    },
    focusMode: false,
    setFocusMode: (focusMode) => set({ focusMode }),
    toggleNavigation: () => {
      const navigationCollapsed = !get().navigationCollapsed;
      set({ navigationCollapsed });
      try { window.localStorage.setItem("lt-navigation-collapsed", String(navigationCollapsed)); }
      catch {}
    },
    cameraX: 0,
    zoomLevel: TIMELINE_DEFAULT_ZOOM_LEVEL,
    trackHeight:
      typeof window === "undefined"
        ? TIMELINE_DEFAULT_TRACK_HEIGHT
        : readStoredTrackHeight(),
    selectedTrackIds: [],
    selectedClipId: null,
    selectedClipIds: [],
    selectedSectionId: null,
    selectedTempoMarkerId: null,
    selectedTimeSignatureMarkerId: null,
    selectedMarkers: [],
    markerSelectionAnchor: null,
    selectedTimelineItems: [],
    timelineItemAnchor: null,
    snapEnabled: TIMELINE_DEFAULT_SNAP_ENABLED,
    followPlayheadEnabled: TIMELINE_DEFAULT_FOLLOW_PLAYHEAD_ENABLED,
    followSongTracksEnabled: false,
    midiLearnMode: null,
    trackReorderMode: false,
    markerPositionEditorId: null,
    expandedTrackId: null,
    selectionMixOpen: false,
    missingMediaOpen: false,
    areaSelectMode: false,
    viewMode: readStoredDefaultViewMode(DEFAULT_VIEW_MODE),
    returnViewMode: null,
    setReturnViewMode: (returnViewMode) => set({ returnViewMode }),
    setViewMode: (viewMode) => {
      set({ viewMode, returnViewMode: null });
    },
    toggleViewMode: () => {
      set((state) => {
        const viewMode = stepViewMode(state.viewMode, 1);
        return { viewMode, returnViewMode: null };
      });
    },
    toggleViewModeBackward: () => {
      set((state) => {
        const viewMode = stepViewMode(state.viewMode, -1);
        return { viewMode, returnViewMode: null };
      });
    },
    setCameraX: (cameraX) => {
      set({ cameraX: Number.isFinite(cameraX) ? Math.max(0, cameraX) : 0 });
    },
    setZoomLevel: (zoomLevel) => {
      set((state) => ({
        zoomLevel:
          typeof zoomLevel === "function" ? zoomLevel(state.zoomLevel) : zoomLevel,
      }));
    },
    setTrackHeight: (trackHeight) => {
      const previous = get().trackHeight;
      set((state) => ({
        trackHeight:
          typeof trackHeight === "function" ? trackHeight(state.trackHeight) : trackHeight,
      }));
      const next = get().trackHeight;
      if (next !== previous && Number.isFinite(next)) {
        storeTrackHeight(next);
      }
    },
    setSelectedTrackIds: (selectedTrackIds) => {
      set({
        selectedTrackIds,
        selectedClipId: null,
        selectedClipIds: [],
        ...CLEAR_RULER_MARKERS,
      });
    },
    setSelectedClipId: (selectedClipId) => {
      set({
        selectedClipId,
        selectedClipIds: selectedClipId ? [selectedClipId] : [],
        ...CLEAR_RULER_MARKERS,
      });
    },
    setSelectedClipIds: (selectedClipIds) => {
      set({
        selectedTrackIds: [],
        selectedClipId: selectedClipIds.at(-1) ?? null,
        selectedClipIds,
        selectedSectionId: null,
        ...CLEAR_RULER_MARKERS,
      });
    },
    toggleClipSelection: (clipId) => {
      set((state) => {
        const selectedClipIds = state.selectedClipIds.includes(clipId)
          ? state.selectedClipIds.filter((id) => id !== clipId)
          : [...state.selectedClipIds, clipId];
        return {
          selectedTrackIds: [],
          selectedClipId: selectedClipIds.at(-1) ?? null,
          selectedClipIds,
          selectedSectionId: null,
          ...CLEAR_RULER_MARKERS,
        };
      });
    },
    setSelectedSectionId: (selectedSectionId) => {
      set({ selectedSectionId, ...CLEAR_RULER_MARKERS });
    },
    selectTempoMarker: (selectedTempoMarkerId) => {
      set({
        ...EMPTY_SELECTION,
        selectedTempoMarkerId,
        markerSelectionAnchor: selectedTempoMarkerId
          ? { kind: "tempo", id: selectedTempoMarkerId }
          : null,
      });
    },
    selectTimeSignatureMarker: (selectedTimeSignatureMarkerId) => {
      set({
        ...EMPTY_SELECTION,
        selectedTimeSignatureMarkerId,
        markerSelectionAnchor: selectedTimeSignatureMarkerId
          ? { kind: "timeSignature", id: selectedTimeSignatureMarkerId }
          : null,
      });
    },
    setSelectedMarkers: (markers, anchor) => {
      set((state) => ({
        ...markerSelectionFields(markers),
        markerSelectionAnchor: anchor ?? state.markerSelectionAnchor,
      }));
    },
    toggleMarkerSelection: (marker) => {
      set((state) => {
        const current = selectedRulerMarkers(state);
        const next = current.some((entry) => sameMarker(entry, marker))
          ? current.filter((entry) => !sameMarker(entry, marker))
          : [...current, marker];
        return { ...markerSelectionFields(next), markerSelectionAnchor: marker };
      });
    },
    toggleTimelineItemSelection: (item) => {
      set((state) => {
        const has = state.selectedTimelineItems.some(
          (entry) => entry.kind === item.kind && entry.id === item.id,
        );
        return {
          ...EMPTY_SELECTION,
          selectedTimelineItems: has
            ? state.selectedTimelineItems.filter(
                (entry) => !(entry.kind === item.kind && entry.id === item.id),
              )
            : [...state.selectedTimelineItems, item],
          timelineItemAnchor: item,
        };
      });
    },
    setSelectedTimelineItems: (items) => {
      set({ ...EMPTY_SELECTION, selectedTimelineItems: items, timelineItemAnchor: items[0] ?? null });
    },
    extendTimelineItemSelection: (range) => {
      set((state) => {
        const next = [...state.selectedTimelineItems];
        for (const item of range) {
          if (!next.some((entry) => entry.kind === item.kind && entry.id === item.id)) {
            next.push(item);
          }
        }
        return {
          ...EMPTY_SELECTION,
          selectedTimelineItems: next,
          timelineItemAnchor: state.timelineItemAnchor,
        };
      });
    },
    clearSelection: () => {
      // Soltar la seleccion sale tambien de los modos de sumar: si no, el
      // siguiente toque volveria a sumar sin que nadie lo haya pedido.
      set({ ...EMPTY_SELECTION, areaSelectMode: false, markerSelectionAnchor: null });
    },
    /** Como `clearSelection`, pero no toca el estado si no había nada
     * seleccionado. El fondo del timeline llama a esto en CADA clic de salto y
     * `clearSelection` publica arrays nuevos: sin la guarda, cada clic en el
     * hueco vacío re-renderizaría a todos los suscriptores de la selección. */
    clearSelectionIfAny: () => {
      const state = get();
      if (
        state.selectedTrackIds.length === 0 &&
        state.selectedClipIds.length === 0 &&
        state.selectedClipId === null &&
        state.selectedSectionId === null &&
        state.selectedTempoMarkerId === null &&
        state.selectedTimeSignatureMarkerId === null &&
        state.selectedMarkers.length === 0 &&
        state.selectedTimelineItems.length === 0
      ) {
        return;
      }
      state.clearSelection();
    },
    selectTrack: (selectedTrackIds) => {
      set({
        ...EMPTY_SELECTION,
        selectedTrackIds,
      });
    },
    selectClip: (clipId, _trackId = null) => {
      set({
        ...EMPTY_SELECTION,
        selectedClipId: clipId,
        selectedClipIds: clipId ? [clipId] : [],
      });
    },
    selectSection: (sectionId) => {
      set({
        ...EMPTY_SELECTION,
        selectedSectionId: sectionId,
        markerSelectionAnchor: sectionId ? { kind: "section", id: sectionId } : null,
      });
    },
    setSnapEnabled: (snapEnabled) => {
      set((state) => ({
        snapEnabled:
          typeof snapEnabled === "function" ? snapEnabled(state.snapEnabled) : snapEnabled,
      }));
    },
    toggleSnapEnabled: () => {
      set((state) => ({ snapEnabled: !state.snapEnabled }));
    },
    setFollowPlayheadEnabled: (followPlayheadEnabled) => {
      set((state) => ({
        followPlayheadEnabled:
          typeof followPlayheadEnabled === "function"
            ? followPlayheadEnabled(state.followPlayheadEnabled)
            : followPlayheadEnabled,
      }));
    },
    toggleFollowPlayheadEnabled: () => {
      set((state) => ({
        followPlayheadEnabled: !state.followPlayheadEnabled,
      }));
    },
    toggleFollowSongTracksEnabled: () => {
      set((state) => ({
        followSongTracksEnabled: !state.followSongTracksEnabled,
      }));
    },
    setMidiLearnMode: (midiLearnMode) => {
      if (midiLearnMode !== null) recordProductEvent("feature_midi_learn");
      set({ midiLearnMode });
    },
    setTrackReorderMode: (trackReorderMode) => {
      set((state) => ({
        trackReorderMode,
        areaSelectMode: trackReorderMode ? false : state.areaSelectMode,
      }));
    },
    toggleTrackReorderMode: () => {
      set((state) => ({
        trackReorderMode: !state.trackReorderMode,
        areaSelectMode: state.trackReorderMode ? state.areaSelectMode : false,
      }));
    },
    setMarkerPositionEditorId: (markerPositionEditorId) => {
      set({ markerPositionEditorId });
    },
    // Una sola fila desplegada a la vez: son controles a tamaño de dedo y dos
    // abiertas se taparían entre ellas. Y el panel de mezcla de la barra es esa
    // misma fila para la selección, así que tampoco puede convivir con ella.
    toggleExpandedTrackId: (trackId) => {
      set((state) => {
        const expandedTrackId =
          state.expandedTrackId === trackId ? null : trackId;
        return {
          expandedTrackId,
          selectionMixOpen: expandedTrackId ? false : state.selectionMixOpen,
        };
      });
    },
    setExpandedTrackId: (expandedTrackId) => {
      set((state) => ({
        expandedTrackId,
        selectionMixOpen: expandedTrackId ? false : state.selectionMixOpen,
      }));
    },
    setMissingMediaOpen: (missingMediaOpen) => set({ missingMediaOpen }),
    setSelectionMixOpen: (selectionMixOpen) => {
      set((state) => ({
        selectionMixOpen,
        expandedTrackId: selectionMixOpen ? null : state.expandedTrackId,
      }));
    },
    // Excluyente con reordenar: los dos se quedan el arrastre de un dedo
    // sobre las cabeceras.
    setAreaSelectMode: (areaSelectMode) => {
      set((state) => ({
        areaSelectMode,
        trackReorderMode: areaSelectMode ? false : state.trackReorderMode,
      }));
    },
    toggleTrackSelection: (trackId) => {
      set((state) => ({
        ...EMPTY_SELECTION,
        selectedTrackIds: state.selectedTrackIds.includes(trackId)
          ? state.selectedTrackIds.filter((id) => id !== trackId)
          : [...state.selectedTrackIds, trackId],
      }));
    },
  })),
);
