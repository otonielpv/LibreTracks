import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";

import { TrackEqButton } from "../eq/TrackEqButton";
import { CompactMidiStrip, type CompactMidiStripHandlers } from "./CompactMidiStrip";
import { NetworkControls } from "../../network/NetworkControls";

import {
  TRACK_FADER_SCALE,
  faderTicks,
  formatDb,
  gainToPosition,
  positionToDb,
  positionToGain,
  snapPositionToUnity,
} from "@libretracks/shared/faderScale";

// Tick marks positioned at their true travel offset (0 dB is ~30% down, not
// centred). Computed once — the scale never changes.
const TRACK_FADER_TICKS = faderTicks(TRACK_FADER_SCALE);

import type { TrackSummary } from "../desktopApi";
import { DRAG_THRESHOLD_PX } from "../constants";
import { TrackMeter } from "../tracks/TrackMeter";
import { trackRowSegments } from "../tracks/trackRowWindowing";
import { useMixerStripWindow } from "./useMixerStripWindow";
import { useTransportStore, type OptimisticMixState } from "../store";
import { useTimelineUIStore } from "../uiStore";
import { useTouchContextMenu } from "../timeline/useTouchContextMenu";
import { useIsInMidiBank } from "../midi/midiBankStore";
import { trackTarget } from "../midi/controllerTargets";
import { MidiMappable, useMidiMappable } from "../midi/MidiMappable";
import { grabHalfReach, useCapOnlyRange } from "./faderGrab";

/**
 * Reusable horizontal-scroll mixer that lays out one vertical channel strip
 * per track. Lives in its own file (rather than nested inside CompactView)
 * so the DAW view can mount it too if we ever want a global mixer there.
 *
 * The mixer is presentational — it does not own track state. All mutations
 * happen via the callbacks passed in, the same way the DAW track header
 * dispatches them, so optimistic store updates stay consistent between
 * views.
 */

export type CompactMixerHandlers = {
  onToggleMute: (trackId: string) => void;
  onToggleSolo: (trackId: string) => void;
  onToggleTranspose: (trackId: string) => void;
  onVolumeChange: (trackId: string, nextVolume: number) => void;
  onCommitVolume: (trackId: string) => void;
  onPanChange: (trackId: string, nextPan: number) => void;
  onCommitPan: (trackId: string) => void;
  onAudioToChange: (trackId: string, nextAudioTo: string) => void;
  /** Quita el solo de todas las pistas (botón "Quitar solos" de cada vista). */
  onClearSolo?: () => void;
};

type CompactMixerProps = {
  tracks: TrackSummary[];
  audioRoutingOptions: Array<{ value: string; label: string }>;
  handlers: CompactMixerHandlers;
  /** Fire the same DAW track context menu when the user right-clicks a
   * strip. The parent owns the menu so the seven existing actions
   * (insert, rename, color, delete, indent, unindent, …) reuse one
   * implementation. */
  onTrackContextMenu: (
    event: ReactMouseEvent<HTMLDivElement>,
    trackId: string,
  ) => void;
  /** Track ids that currently have at least one clip inside the song
   * the playhead is on. Calculated by the parent because it has the
   * playhead + song data already. `null` means "no active song" —
   * in that case the filter is ignored and every track shows. */
  activeSongTrackIds: Set<string> | null;
  /** When true the mixer hides tracks that don't have a clip inside
   * the active song (using `activeSongTrackIds`). State is owned by
   * the parent so the toggle UI can live in the TimelineToolbar
   * instead of stealing strip-band space. */
  filterActiveSong: boolean;
  /** Folder track ids the user has folded. Shared with the DAW track
   * header (same set, same toggle) so a folder folded in one view is
   * folded in the other. */
  collapsedFolders: Set<string>;
  /** Fold / unfold a folder. Same handler the DAW header uses, so the
   * collapsed flag is persisted to the song by one implementation. */
  onToggleFolder: (trackId: string) => void;
  /** When given, MIDI tracks get their own strip (on/off and routing, no
   * fader). Without it they keep the audio strip, as before (Compacta). */
  midiStrip?: CompactMidiStripHandlers;
} & CompactMixerProps_DragSelection;

/** Default colour applied to a track strip when track.color is null, the
 * way Reaper paints unset tracks with a neutral grey rather than leaving
 * them transparent. Folder tracks get a slightly different default so the
 * eye can still tell folder strips apart from leaf audio strips when no
 * user colour is configured anywhere in the project. */
const DEFAULT_TRACK_ACCENT = "rgb(var(--lt-c-bacac5, 186 202 197) / 0.35)";
const DEFAULT_FOLDER_ACCENT = "rgb(var(--lt-accent-rgb) / 0.55)";

/**
 * Strips the mixer should render. With the filter off — or with no active
 * song under the playhead — every track shows, exactly as before. With it
 * on, keep the active song's tracks PLUS every ancestor folder of those
 * tracks, so a visible child never appears orphaned under a hidden parent.
 * Track order is always the project's own.
 */
export function resolveVisibleTracks(
  tracks: TrackSummary[],
  activeSongTrackIds: Set<string> | null,
  filterActiveSong: boolean,
  collapsedFolders: Set<string> = EMPTY_COLLAPSED,
): TrackSummary[] {
  return resolveMixerRows(
    tracks,
    activeSongTrackIds,
    filterActiveSong,
    collapsedFolders,
  ).tracks;
}

/**
 * The strips to render, plus how many strips each collapsed folder is hiding.
 *
 * The count is what the folded folder reports on its face ("3 pistas"), so it
 * counts strips the user would actually get back by unfolding: descendants at
 * any depth, and only those that survived the active-song filter. Deriving it
 * from the same walk that hides them is what keeps the two in agreement — a
 * separate "children of this folder" count would over-report as soon as the
 * song filter dropped one, or under-report on a nested folder.
 */
export function resolveMixerRows(
  tracks: TrackSummary[],
  activeSongTrackIds: Set<string> | null,
  filterActiveSong: boolean,
  collapsedFolders: Set<string> = EMPTY_COLLAPSED,
): { tracks: TrackSummary[]; hiddenCountByFolderId: Map<string, number> } {
  const songFiltered = filterActiveSong && activeSongTrackIds
    ? filterToActiveSong(tracks, activeSongTrackIds)
    : tracks;

  return hideCollapsedDescendants(songFiltered, collapsedFolders);
}

const EMPTY_COLLAPSED: Set<string> = new Set();

function filterToActiveSong(
  tracks: TrackSummary[],
  activeSongTrackIds: Set<string>,
): TrackSummary[] {
  const byId = new Map(tracks.map((track) => [track.id, track]));
  const visibleIds = new Set<string>(activeSongTrackIds);
  for (const id of activeSongTrackIds) {
    let current = byId.get(id);
    while (current?.parentTrackId) {
      if (visibleIds.has(current.parentTrackId)) break;
      visibleIds.add(current.parentTrackId);
      current = byId.get(current.parentTrackId);
    }
  }

  return tracks.filter((track) => visibleIds.has(track.id));
}

/**
 * Drops every descendant of a collapsed folder, at any depth. Mirrors the
 * arrangement's buildVisibleTracks(): a child is visible only when its parent
 * is both visible and expanded, so folding a top-level folder also folds the
 * sub-folders nested inside it.
 *
 * Unlike the arrangement, the list handed to the mixer can already be a subset
 * (the active-song filter above may have removed a strip), so visibility is
 * resolved against the full ancestor chain rather than the previous row.
 */
function hideCollapsedDescendants(
  tracks: TrackSummary[],
  collapsedFolders: Set<string>,
): { tracks: TrackSummary[]; hiddenCountByFolderId: Map<string, number> } {
  const hiddenCountByFolderId = new Map<string, number>();
  if (collapsedFolders.size === 0) {
    return { tracks, hiddenCountByFolderId };
  }

  const byId = new Map(tracks.map((track) => [track.id, track]));
  const visible = tracks.filter((track) => {
    let current = byId.get(track.parentTrackId ?? "");
    const seen = new Set<string>([track.id]);
    // The OUTERMOST collapsed ancestor is the one whose face the user reads,
    // so keep walking past an inner fold and credit the hidden strip there.
    let hiddenBy: string | null = null;
    while (current) {
      if (collapsedFolders.has(current.id)) hiddenBy = current.id;
      if (seen.has(current.id)) break; // defensive: parent cycle
      seen.add(current.id);
      current = byId.get(current.parentTrackId ?? "");
    }
    if (!hiddenBy) return true;
    hiddenCountByFolderId.set(
      hiddenBy,
      (hiddenCountByFolderId.get(hiddenBy) ?? 0) + 1,
    );
    return false;
  });

  return { tracks: visible, hiddenCountByFolderId };
}

function CompactMixerComponent({
  tracks,
  audioRoutingOptions,
  handlers,
  onTrackContextMenu,
  selectedTrackIds,
  onTrackSelect,
  onTrackDragStart,
  activeSongTrackIds,
  filterActiveSong,
  collapsedFolders,
  onToggleFolder,
  midiStrip,
}: CompactMixerProps) {
  const trackReorderMode = useTimelineUIStore(
    (state) => state.trackReorderMode,
  );
  // Build a (childTrackId → parent colour / parent name) lookup once so each
  // strip can render its Reaper-style folder cue (a thin coloured ribbon on
  // the left edge + a tiny "↳ Parent" hint under the strip name) without
  // having to walk the project's track tree at render time.
  const trackById = new Map(tracks.map((track) => [track.id, track]));
  const parentInfoByTrackId = new Map<
    string,
    { color: string; name: string }
  >();
  for (const track of tracks) {
    if (!track.parentTrackId) continue;
    const parent = trackById.get(track.parentTrackId);
    if (!parent) continue;
    parentInfoByTrackId.set(track.id, {
      color: parent.color ?? DEFAULT_FOLDER_ACCENT,
      name: parent.name,
    });
  }

  // Tracks the user will actually see. When the filter is on AND there
  // is an active song, keep tracks whose id is in the active-song set
  // PLUS every ancestor folder of those tracks (so the parent hierarchy
  // remains visible and a child doesn't appear orphaned). When the
  // filter is off, or no song is active, show everything as before.
  const { tracks: visibleTracks, hiddenCountByFolderId } = useMemo(
    () =>
      resolveMixerRows(
        tracks,
        activeSongTrackIds,
        filterActiveSong,
        collapsedFolders,
      ),
    [collapsedFolders, filterActiveSong, activeSongTrackIds, tracks],
  );

  // A big session mounts only the strips near the visible band. See
  // ./useMixerStripWindow.
  const stripsRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const scroller = stripsRef.current;
    if (!trackReorderMode || !scroller) return;

    let activePointer: {
      id: number;
      type: string;
      startX: number;
      startY: number;
      x: number;
      y: number;
      dragging: boolean;
    } | null = null;
    let frameId = 0;
    const stopFrame = () => {
      if (frameId === 0) return;
      window.cancelAnimationFrame(frameId);
      frameId = 0;
    };
    function scheduleFrame() {
      if (frameId === 0) frameId = window.requestAnimationFrame(scrollAtEdge);
    }
    function scrollAtEdge() {
      frameId = 0;
      const currentScroller = stripsRef.current;
      if (!activePointer?.dragging || !currentScroller) return;
      const bounds = currentScroller.getBoundingClientRect();
      const edge = Math.min(64, bounds.width * 0.18);
      if (edge <= 0) return;
      let delta = 0;
      if (activePointer.x < bounds.left + edge) {
        const intensity = Math.min(1, (bounds.left + edge - activePointer.x) / edge);
        delta = -Math.max(1, intensity * 16);
      } else if (activePointer.x > bounds.right - edge) {
        const intensity = Math.min(1, (activePointer.x - (bounds.right - edge)) / edge);
        delta = Math.max(1, intensity * 16);
      }
      if (delta === 0) return;
      const previous = currentScroller.scrollLeft;
      currentScroller.scrollLeft += delta;
      if (currentScroller.scrollLeft === previous) return;
      const move = new Event("pointermove", { cancelable: true });
      Object.defineProperties(move, {
        pointerId: { value: activePointer.id },
        pointerType: { value: activePointer.type },
        clientX: { value: activePointer.x },
        clientY: { value: activePointer.y },
      });
      window.dispatchEvent(move);
      scheduleFrame();
    }
    const onPointerDown = (event: PointerEvent) => {
      if (
        event.button !== 0 ||
        !(event.target instanceof Element) ||
        !event.target.closest(".lt-compact-mixer-strip [data-strip-noninteractive]")
      ) {
        return;
      }
      activePointer = {
        id: event.pointerId,
        type: event.pointerType,
        startX: event.clientX,
        startY: event.clientY,
        x: event.clientX,
        y: event.clientY,
        dragging: false,
      };
    };
    const onPointerMove = (event: PointerEvent) => {
      if (!activePointer || activePointer.id !== event.pointerId) return;
      activePointer.x = event.clientX;
      activePointer.y = event.clientY;
      if (
        !activePointer.dragging &&
        Math.hypot(event.clientX - activePointer.startX, event.clientY - activePointer.startY) <
          DRAG_THRESHOLD_PX
      ) {
        return;
      }
      activePointer.dragging = true;
      scheduleFrame();
    };
    const onPointerEnd = (event: PointerEvent) => {
      if (activePointer?.id !== event.pointerId) return;
      activePointer = null;
      stopFrame();
    };

    scroller.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("pointermove", onPointerMove, true);
    window.addEventListener("pointerup", onPointerEnd, true);
    window.addEventListener("pointercancel", onPointerEnd, true);
    return () => {
      activePointer = null;
      stopFrame();
      scroller.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("pointermove", onPointerMove, true);
      window.removeEventListener("pointerup", onPointerEnd, true);
      window.removeEventListener("pointercancel", onPointerEnd, true);
    };
  }, [trackReorderMode]);
  const stripIds = useMemo(() => visibleTracks.map((track) => track.id), [visibleTracks]);
  const { rowWindow, layout, geometry } = useMixerStripWindow(stripsRef, stripIds);
  const segments =
    rowWindow.isWindowed && layout && geometry
      ? trackRowSegments(layout, rowWindow)
      : null;

  const renderStrip = (track: TrackSummary) =>
    midiStrip && track.kind === "midi" ? (
      <CompactMidiStrip
        key={track.id}
        track={track}
        handlers={midiStrip}
        isSelected={selectedTrackIds.includes(track.id)}
        onContextMenu={onTrackContextMenu}
        onSelect={onTrackSelect}
        onDragStart={onTrackDragStart}
      />
    ) : (
          <CompactMixerStrip
            key={track.id}
            track={track}
            audioRoutingOptions={audioRoutingOptions}
            handlers={handlers}
            parentInfo={parentInfoByTrackId.get(track.id) ?? null}
            onContextMenu={onTrackContextMenu}
            isSelected={selectedTrackIds.includes(track.id)}
            onSelect={onTrackSelect}
            onDragStart={onTrackDragStart}
            isCollapsed={collapsedFolders.has(track.id)}
            hiddenChildCount={hiddenCountByFolderId.get(track.id) ?? 0}
            onToggleFolder={onToggleFolder}
          />
  );

  return (
    <NetworkControls permission="edit">
    <div
      className={`lt-compact-mixer ${trackReorderMode ? "is-track-reorder-mode" : ""}`}
    >
      <div className="lt-compact-mixer-strips" ref={stripsRef}>
        {segments && geometry
          ? segments.map((segment) =>
              segment.kind === "row" ? (
                renderStrip(visibleTracks[segment.index])
              ) : (
                <CompactMixerSpacer
                  key={segment.key}
                  strips={Math.round(segment.height / geometry.pitch)}
                  pitch={geometry.pitch}
                  gap={geometry.gap}
                />
              ),
            )
          : visibleTracks.map(renderStrip)}
      </div>
    </div>
    </NetworkControls>
  );
}

export const CompactMixer = memo(CompactMixerComponent);

/** Stands in for `strips` unmounted strips. The flex gap also wraps the
 * spacer, so k strips are k pitches minus one gap. */
function CompactMixerSpacer({ strips, pitch, gap }: { strips: number; pitch: number; gap: number }) {
  const width = Math.max(0, strips * pitch - gap);
  return (
    <div
      className="lt-compact-mixer-spacer"
      aria-hidden="true"
      style={{ flexBasis: width, width }}
    />
  );
}

type CompactMixerProps_DragSelection = {
  /** Track ids the user has selected. Mirrors the project-wide
   * selection so changes made from the DAW track header stay in sync
   * here, and vice-versa. */
  selectedTrackIds: string[];
  /** Forwarded down to each strip — shared with the DAW track header
   * so the multi-select rules (Ctrl/Shift) behave identically. */
  onTrackSelect: (
    trackId: string,
    trackName: string,
    event: ReactMouseEvent<HTMLDivElement>,
  ) => void;
  /** Pointer-down on a strip handle starts the reorder drag. */
  onTrackDragStart: (
    event:
      | ReactMouseEvent<HTMLDivElement>
      | ReactPointerEvent<HTMLDivElement>,
    trackId: string,
  ) => void;
};

type CompactMixerStripProps = {
  track: TrackSummary;
  audioRoutingOptions: Array<{ value: string; label: string }>;
  handlers: CompactMixerHandlers;
  parentInfo: { color: string; name: string } | null;
  onContextMenu: (
    event: ReactMouseEvent<HTMLDivElement>,
    trackId: string,
  ) => void;
  /** True when this strip's track id is in the project selection. We
   * mirror the DAW track-header `is-selected` styling so the user
   * sees a consistent selection signal in both views. */
  isSelected: boolean;
  /** Click on a non-interactive part of the strip — selects this
   * track using the same shared selection logic as the DAW header
   * (single / Ctrl-toggle / Shift-range). Caller passes the event so
   * we don't duplicate the modifier-key decision tree here. */
  onSelect: (
    trackId: string,
    trackName: string,
    event: ReactMouseEvent<HTMLDivElement>,
  ) => void;
  /** Pointer-down on a non-interactive part of the strip starts the
   * drag-to-reorder gesture. Caller decides if the move was big
   * enough to count as a drag (vs. plain click). Same contract the
   * DAW track header uses. */
  onDragStart: (
    event:
      | ReactMouseEvent<HTMLDivElement>
      | ReactPointerEvent<HTMLDivElement>,
    trackId: string,
  ) => void;
  /** Only meaningful on a folder strip: whether its children are folded. */
  isCollapsed: boolean;
  /** Strips this folder is currently hiding — shown on its face while
   * folded so the user knows what unfolding gives back. 0 when expanded. */
  hiddenChildCount: number;
  onToggleFolder: (trackId: string) => void;
};

// Snap thresholds: when the slider lands within this fraction of the
// snap target, the value pulls to the target. 3% of the slider range
// matches the "feels-magnetic" zone in Ableton and most other DAWs.
// The fader now runs in *position* space [0,1] with an Ableton-style dB curve;
// unity (0 dB) lives at `unityPosition`, so that's where the fader snaps — eso
// lo lleva `snapPositionToUnity`, compartido con la fila de faders de la
// cabecera de pista para que las dos vistas se comporten igual.
const PAN_SNAP_TARGET = 0.0;
const PAN_SNAP_RANGE = 2.0; // slider runs -1..1
const PAN_SNAP_THRESHOLD = PAN_SNAP_RANGE * 0.03;
// Holding Shift while dragging a fader scales pointer travel by this factor for
// fine dB adjustments (Reaper-style). Also bypasses the snap, since a crawl
// doesn't want the magnet fighting it.
const FINE_DRAG_FACTOR = 0.25;

function applySnap(
  value: number,
  target: number,
  threshold: number,
  bypass: boolean,
): number {
  if (bypass) return value;
  return Math.abs(value - target) <= threshold ? target : value;
}

function CompactMixerStripComponent({
  track,
  audioRoutingOptions,
  handlers,
  parentInfo,
  onContextMenu,
  isSelected,
  onSelect,
  onDragStart,
  isCollapsed,
  hiddenChildCount,
  onToggleFolder,
}: CompactMixerStripProps) {
  const isInMidiBank = useIsInMidiBank(track.id);
  const volumeMap = useMidiMappable(trackTarget(track.id, "volume"), track.name);
  const panMap = useMidiMappable(trackTarget(track.id, "pan"), track.name);
  const { t } = useTranslation();
  const isFolder = track.kind === "folder";
  // Mirror the DAW TrackHeaderItem: tracks that live inside a folder
  // get an "Inherited (Folder)" option prepended to their routing
  // dropdown so the user can route the strip to the parent's bus
  // instead of picking an explicit destination.
  const effectiveRoutingOptions = useMemo(() => {
    if (!track.parentTrackId) {
      return audioRoutingOptions;
    }
    return [
      {
        value: "inherit",
        label: t("trackHeader.inherited", {
          defaultValue: "Inherited (Folder)",
        }),
      },
      ...audioRoutingOptions,
    ];
  }, [audioRoutingOptions, track.parentTrackId, t]);
  // Track accent (drives --track-accent CSS var). If the track has a user
  // colour use it; otherwise pick a neutral default that's visible but
  // doesn't compete for attention. Folder strips get a slightly bolder
  // default so they stand out from leaf tracks even before the user
  // colours anything.
  const trackAccent =
    track.color ?? (isFolder ? DEFAULT_FOLDER_ACCENT : DEFAULT_TRACK_ACCENT);
  // Mirror the DAW track header's optimistic-state pattern: while the user
  // drags the volume or pan slider the live value lives in the store; the
  // committed value lives on `track`. We read the optimistic value (if any)
  // and fall back to the persisted one so the slider tracks the pointer
  // with zero IPC delay.
  const optimisticMix = useTransportStore(
    (state) => state.optimisticMix[track.id] ?? null,
  );
  const muted = effectiveBool(optimisticMix?.muted, track.muted);
  const solo = effectiveBool(optimisticMix?.solo, track.solo);
  const volume = effectiveNumber(optimisticMix?.volume, track.volume);
  const volumePosition = gainToPosition(volume, TRACK_FADER_SCALE);
  const pan = effectiveNumber(optimisticMix?.pan, track.pan);

  // Track Shift state via global key listeners so the slider's onChange
  // can read it without the event object: ChangeEvent doesn't carry
  // modifier flags. Pressing Shift while dragging temporarily disables
  // the snap so the user can adjust right across unity / centre.
  const shiftPressedRef = useRef(false);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Shift") shiftPressedRef.current = true;
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Shift") shiftPressedRef.current = false;
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, []);

  const applyPan = useCallback(
    (next: number) => {
      if (!Number.isFinite(next)) return;
      handlers.onPanChange(track.id, applySnap(next, PAN_SNAP_TARGET, PAN_SNAP_THRESHOLD, shiftPressedRef.current));
    },
    [handlers, track.id],
  );
  // Only the thumb moves the pan; the rest of it scrolls the mixer (faderGrab).
  const panRange = useCapOnlyRange({
    min: -1,
    max: 1,
    step: 0.01,
    onChange: applyPan,
    onCommit: () => handlers.onCommitPan(track.id),
    onGrab: (grabbing) => setIsPanDragging(grabbing),
  });
  // The keyboard (the pointer goes to the layer over the slider).
  const handlePanInput = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => applyPan(Number(event.target.value)),
    [applyPan],
  );

  // Double-click resets to the snap target — Ableton-style "reset to unity"
  // for the fader and "reset to centre" for the pan. After the reset we
  // also commit so the snapshot reflects the new value immediately rather
  // than waiting for the next pointer-up.
  const handleVolumeDoubleClick = useCallback(() => {
    // Reset to unity (0 dB, gain 1.0).
    handlers.onVolumeChange(track.id, 1.0);
    handlers.onCommitVolume(track.id);
  }, [handlers, track.id]);

  const handlePanDoubleClick = useCallback(() => {
    handlers.onPanChange(track.id, PAN_SNAP_TARGET);
    handlers.onCommitPan(track.id);
  }, [handlers, track.id]);

  // Tooltip flag used to show the current pan value while the user drags
  // the slider, the way Ableton overlays the numeric value next to the
  // thumb. Set on pointerdown, cleared on pointerup/cancel.
  const [isPanDragging, setIsPanDragging] = useState(false);
  const lastTouchPointerDownAtRef = useRef(0);
  const touchMenu = useTouchContextMenu({
    ignoreTarget: (target) =>
      target instanceof Element &&
      target.closest("button, input, select, textarea, [role='slider']") !== null,
  });

  const handleAudioToChange = useCallback(
    (event: ChangeEvent<HTMLSelectElement>) => {
      handlers.onAudioToChange(track.id, event.target.value);
    },
    [handlers, track.id],
  );

  // Treat a mousedown/click on the strip background or its name area
  // as a track-selection / drag-start gesture. We deliberately ignore
  // clicks that originate on the toggle buttons, fader, pan slider,
  // routing select, or any other native control inside the strip —
  // those have their own handlers and shouldn't double-fire selection
  // or accidentally start a track drag while the user is moving a
  // fader. The `data-strip-noninteractive` data-attribute below is
  // the contract we use to mark "selectable" zones.
  const isSelectableTarget = (target: EventTarget | null) => {
    if (!(target instanceof HTMLElement)) return false;
    return Boolean(target.closest("[data-strip-noninteractive]"));
  };

  const handleStripMouseDown = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      if (Date.now() - lastTouchPointerDownAtRef.current < 1000) return;
      if (event.button !== 0) return;
      if (!isSelectableTarget(event.target)) return;
      onDragStart(event, track.id);
    },
    [onDragStart, track.id],
  );

  const handleStripPointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      if (!isSelectableTarget(event.target)) return;
      if (event.pointerType === "touch") {
        lastTouchPointerDownAtRef.current = Date.now();
      }
      onDragStart(event, track.id);
    },
    [onDragStart, track.id],
  );

  const handleStripClick = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      if (touchMenu.consumeTriggered()) {
        event.preventDefault();
        return;
      }
      if (event.button !== 0) return;
      if (!isSelectableTarget(event.target)) return;
      onSelect(track.id, track.name, event);
    },
    [onSelect, touchMenu, track.id, track.name],
  );

  return (
    <div
      className={`lt-compact-mixer-strip is-fader-strip ${
        isFolder ? "is-folder" : ""
      } ${isFolder && isCollapsed ? "is-folded" : ""} ${
        parentInfo ? "is-child" : ""
      } ${isSelected ? "is-selected" : ""} ${isInMidiBank ? "is-midi-bank" : ""}`}
      data-track-id={track.id}
      style={
        {
          ["--track-accent" as string]: trackAccent,
          ...(parentInfo
            ? { ["--parent-accent" as string]: parentInfo.color }
            : null),
        } as React.CSSProperties
      }
      onPointerDown={handleStripPointerDown}
      onMouseDown={handleStripMouseDown}
      onClick={handleStripClick}
      onPointerDownCapture={touchMenu.begin}
      onPointerMoveCapture={touchMenu.move}
      onPointerUpCapture={touchMenu.cancel}
      onPointerCancelCapture={touchMenu.cancel}
      onContextMenu={(event) => {
        event.preventDefault();
        onContextMenu(event, track.id);
      }}
    >
      {/* The name + parent-hint band acts as the strip's "handle".
          data-strip-noninteractive opts it into selection / drag-start
          via the bubbling handlers on the strip root; controls below
          deliberately omit this attribute so they keep their own
          click semantics. */}
      <div
        className="lt-compact-mixer-strip-name"
        title={track.name}
        data-strip-noninteractive=""
      >
        {isFolder ? (
          // Ableton-style disclosure triangle: the control is the chevron,
          // and the direction of its point states expanded vs folded. The
          // folder icon next to it stays decorative — an icon that only
          // identifies the row type reads as a label, not a button.
          <button
            type="button"
            className="lt-compact-mixer-fold material-symbols-outlined"
            aria-expanded={!isCollapsed}
            aria-label={
              isCollapsed
                ? t("trackHeader.expand", { name: track.name })
                : t("trackHeader.collapse", { name: track.name })
            }
            title={
              isCollapsed
                ? t("trackHeader.expand", { name: track.name })
                : t("trackHeader.collapse", { name: track.name })
            }
            // The button sits inside the name band, which is the strip's
            // drag handle — without stopping mousedown, pressing the chevron
            // would arm a reorder drag instead of folding.
            onMouseDown={(event) => event.stopPropagation()}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              event.stopPropagation();
              onToggleFolder(track.id);
            }}
          >
            {isCollapsed ? "chevron_right" : "expand_more"}
          </button>
        ) : null}
        {/* No folder icon beside the chevron: the strip is only 6.5rem wide,
            and .is-folder already gives it its own background and thicker
            accent. Two glyphs would crowd out the name for no added meaning. */}
        <span className="lt-compact-mixer-strip-name-text">{track.name}</span>
      </div>
      {isFolder && isCollapsed ? (
        // Takes the slot the "↳ Parent" hint uses on child strips, so a
        // folded folder gains this line instead of the strip changing height.
        <button
          type="button"
          className="lt-compact-mixer-strip-hidden-count"
          // No aria-label: its own text ("3 pistas ocultas") is the better
          // announcement, and reusing the chevron's label would put two
          // identically-named controls on the same strip.
          title={t("trackHeader.expand", { name: track.name })}
          onMouseDown={(event) => event.stopPropagation()}
          onPointerDown={(event) => event.stopPropagation()}
          onClick={(event) => {
            event.stopPropagation();
            onToggleFolder(track.id);
          }}
        >
          {t("trackHeader.hiddenCount", { count: hiddenChildCount })}
        </button>
      ) : null}
      {parentInfo ? (
        <div
          className="lt-compact-mixer-strip-parent"
          title={t("compactView.insideFolder", { name: parentInfo.name })}
          data-strip-noninteractive=""
        >
          ↳ {parentInfo.name}
        </div>
      ) : null}

      <div className="lt-compact-mixer-strip-toggles">
        <MidiMappable target={trackTarget(track.id, "mute")} label={`${track.name} · M`}>
          <button
            type="button"
            className={`lt-compact-mixer-toggle is-mute ${muted ? "is-on" : ""}`}
            aria-pressed={muted}
            aria-label={`Mute ${track.name}`}
            onClick={() => handlers.onToggleMute(track.id)}
          >
            M
          </button>
        </MidiMappable>
        <MidiMappable target={trackTarget(track.id, "solo")} label={`${track.name} · S`}>
          <button
            type="button"
            className={`lt-compact-mixer-toggle is-solo ${solo ? "is-on" : ""}`}
            aria-pressed={solo}
            aria-label={`Solo ${track.name}`}
            onClick={() => handlers.onToggleSolo(track.id)}
          >
            S
          </button>
        </MidiMappable>
        <button
          type="button"
          className={`lt-compact-mixer-toggle is-transpose ${
            track.transposeEnabled ? "is-on" : ""
          }`}
          aria-pressed={track.transposeEnabled}
          aria-label={t("compactView.toggleTransposeAria", { name: track.name })}
          onClick={() => handlers.onToggleTranspose(track.id)}
          title={t("compactView.followsTranspose")}
        >
          T
        </button>
        <TrackEqButton trackId={track.id} className="lt-compact-mixer-toggle is-eq" />
      </div>

      {/* Vertical fader + post-fader meter side by side, the way Ableton
          Live lays out its mixer. The fader is a fully custom <div>
          slider driven by pointer events — we can't use a native
          <input type=range> here because the recipes for rotating it
          90° (writing-mode + appearance:slider-vertical) all force
          trade-offs: either the thumb travels horizontally, or
          appearance:slider-vertical wins but discards our custom
          thumb styling. The custom path lets us draw the same console
          fader cap the horizontal faders use (shared/faders.css), and
          travel bottom→top reliably. The meter is a div whose height
          tracks the same `meters[trackId]` dictionary the DAW track
          headers already populate. */}
      <div className={`lt-compact-mixer-fader-wrap ${volumeMap.className}`}>
        <div className="lt-compact-mixer-fader-scale" aria-hidden="true">
          {TRACK_FADER_TICKS.map((tick) => (
            <span
              key={tick.label}
              style={{ top: `${(tick.offsetFromTop * 100).toFixed(2)}%` }}
            >
              {tick.label}
            </span>
          ))}
        </div>
        <CompactVerticalFader
          value={volumePosition}
          onChange={(nextPosition) =>
            handlers.onVolumeChange(
              track.id,
              positionToGain(
                snapPositionToUnity(
                  nextPosition,
                  TRACK_FADER_SCALE,
                  shiftPressedRef.current,
                ),
                TRACK_FADER_SCALE,
              ),
            )
          }
          onCommit={() => handlers.onCommitVolume(track.id)}
          onDoubleClick={handleVolumeDoubleClick}
          ariaLabel={`Volume ${track.name}`}
        />
        <TrackMeter trackId={track.id} />
        {volumeMap.overlay}
      </div>

      {/* Pan slider. Horizontal so it doesn't claim more height inside the
          already-tall strip. -1 → L, 0 → C, +1 → R. The guide row above
          shows L/C/R tick labels so the user reads the slider without
          touching it, and a tooltip floats over the thumb while dragging. */}
      <div className={`lt-compact-mixer-pan-wrap ${panMap.className}`}>
        <div className="lt-compact-mixer-pan-guides" aria-hidden="true">
          <span className="lt-compact-mixer-pan-guide is-left">L</span>
          <span className="lt-compact-mixer-pan-guide is-centre">C</span>
          <span className="lt-compact-mixer-pan-guide is-right">R</span>
        </div>
        <div className="lt-compact-mixer-pan-track">
          <input
            type="range"
            className="lt-compact-mixer-pan lt-fader is-pan"
            min={-1}
            max={1}
            step={0.01}
            value={pan}
            aria-label={t("compactView.panAria", { name: track.name })}
            onChange={handlePanInput}
            onDoubleClick={handlePanDoubleClick}
            ref={panRange.inputRef}
            onKeyUp={(event) => {
              if (isStepperKey(event.key)) handlers.onCommitPan(track.id);
            }}
          />
          <span
            className="lt-cap-only-layer"
            ref={panRange.layerRef}
            onPointerDown={panRange.onPointerDown}
            onDoubleClick={handlePanDoubleClick}
            aria-hidden="true"
          />
          {isPanDragging ? (
            <div
              className="lt-compact-mixer-pan-tooltip"
              style={{ left: `${((pan + 1) / 2) * 100}%` }}
            >
              {formatPan(pan)}
            </div>
          ) : null}
        </div>
        {panMap.overlay}
      </div>

      <select
        className="lt-compact-mixer-audio-to"
        value={track.audioTo}
        aria-label={t("compactView.audioRoutingAria", { name: track.name })}
        onChange={handleAudioToChange}
      >
        {effectiveRoutingOptions.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
    </div>
  );
}

// `parentInfo` se construye de nuevo en cada render del mezclador; se compara
// por contenido para que una tira dentro de una carpeta no repinte cada vez que
// cambia otra pista. El resto de props, por referencia como `memo` a secas.
function areCompactMixerStripPropsEqual(
  previous: CompactMixerStripProps,
  next: CompactMixerStripProps,
): boolean {
  for (const key of Object.keys(next) as Array<keyof CompactMixerStripProps>) {
    if (key === "parentInfo") continue;
    if (previous[key] !== next[key]) return false;
  }
  const a = previous.parentInfo;
  const b = next.parentInfo;
  return a === b || (a !== null && b !== null && a.color === b.color && a.name === b.name);
}

const CompactMixerStrip = memo(
  CompactMixerStripComponent,
  areCompactMixerStripPropsEqual,
);

/**
 * Vertical fader rendered as a custom <div> + pointer events so we can
 * draw the console-style cap and groove (shared/faders.css) while
 * travelling bottom→top reliably.
 * The native <input type=range> route requires either appearance:
 * slider-vertical (which discards custom thumb colouring) or a CSS
 * writing-mode rotation (which in this build mis-rotated the slider
 * into a horizontal one). Custom path sidesteps both gotchas.
 *
 *   value:        current value in [0, 1].
 *   onChange:     called on every pointer move with the new value.
 *                 Caller is responsible for any snap behaviour.
 *   onCommit:     called once the user releases or cancels — same
 *                 contract the original <input> handlers had.
 *   onDoubleClick: reset-to-unity shortcut; caller commits.
 *   ariaLabel:    accessible label propagated to the slider role.
 */
type CompactVerticalFaderProps = {
  value: number;
  onChange: (next: number) => void;
  onCommit: () => void;
  onDoubleClick: () => void;
  ariaLabel: string;
  /** Tooltip text for a position; defaults to the track fader's dB. */
  formatValue?: (position: number) => string;
};


function CompactVerticalFaderComponent({
  value,
  onChange,
  onCommit,
  onDoubleClick,
  ariaLabel,
  formatValue = formatVolume,
}: CompactVerticalFaderProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const draggingRef = useRef(false);
  const [isDragging, setIsDragging] = useState(false);
  const clamp = (n: number) => (n < 0 ? 0 : n > 1 ? 1 : n);

  // Fine-drag anchor: while Shift is held mid-drag we move incrementally from
  // where the pointer was when Shift went down, scaled by FINE_DRAG_FACTOR, so
  // the fader crawls for precise dB tweaks (Reaper-style). Re-anchored whenever
  // Shift toggles so the thumb never jumps.
  const fineAnchorRef = useRef<{ clientY: number; value: number } | null>(null);
  // Where the pointer took the cap, in px from its centre: the drag moves it
  // from there without the value jumping to the pointer. Only the cap (or a
  // finger's reach of it, faderGrab.ts) starts a drag at all.
  const grabOffsetRef = useRef(0);
  const latestValueRef = useRef(value);
  latestValueRef.current = value;

  // A finger on the cap keeps the gesture (the scroll is cancelled); anywhere
  // else on the fader it scrolls the mixer sideways (the track carries
  // `touch-action: pan-x pan-y`, faders.css). Native and non-passive: React's
  // touch handlers cannot cancel.
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return;
    const onTouchStart = (event: TouchEvent) => {
      const touch = event.touches[0];
      if (!touch || !event.cancelable) return;
      const rect = track.getBoundingClientRect();
      const cap = track.querySelector<HTMLElement>(".lt-compact-mixer-fader-thumb");
      const capCentre = rect.bottom - latestValueRef.current * rect.height;
      const reach = grabHalfReach(cap?.getBoundingClientRect().height ?? 0, "touch");
      if (Math.abs(touch.clientY - capCentre) <= reach) event.preventDefault();
    };
    track.addEventListener("touchstart", onTouchStart, { passive: false });
    return () => track.removeEventListener("touchstart", onTouchStart);
  }, []);

  // Map a clientY inside the track to a value in [0, 1] with the
  // bottom of the track being 0 and the top being 1 — i.e. the way
  // every mixer fader on the planet works.
  const valueFromClientY = useCallback((clientY: number) => {
    const track = trackRef.current;
    if (!track) return 0;
    const rect = track.getBoundingClientRect();
    if (rect.height <= 0) return 0;
    const offsetFromBottom = rect.bottom - clientY;
    return clamp(offsetFromBottom / rect.height);
  }, []);

  const handlePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      // Only react to primary button drags. Right-click / middle-click
      // should fall through to the strip-level context menu.
      if (event.button !== 0) return;
      const target = trackRef.current;
      if (!target) return;
      // Only the cap moves the fader (a finger's reach around it on touch):
      // a tap on the track never jumps the level. Shift is a fine drag from
      // where it is, which never jumps either.
      const rect = target.getBoundingClientRect();
      const cap = target.querySelector<HTMLElement>(".lt-compact-mixer-fader-thumb");
      const capHalf = grabHalfReach(cap?.getBoundingClientRect().height ?? 0, event.pointerType);
      const capCentre = rect.bottom - value * rect.height;
      const onCap = rect.height <= 0 || Math.abs(event.clientY - capCentre) <= capHalf;
      if (!onCap && !event.shiftKey) return;
      event.preventDefault();
      target.setPointerCapture(event.pointerId);
      draggingRef.current = true;
      setIsDragging(true);
      if (event.shiftKey) {
        // Start a fine drag: anchor here, keep the current value (no jump).
        fineAnchorRef.current = { clientY: event.clientY, value };
      } else {
        fineAnchorRef.current = null;
        grabOffsetRef.current = rect.height > 0 ? event.clientY - capCentre : 0;
      }
    },
    [onChange, value, valueFromClientY],
  );

  const handlePointerMove = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (!draggingRef.current) return;

      if (event.shiftKey) {
        const track = trackRef.current;
        const height = track?.getBoundingClientRect().height ?? 0;
        if (height <= 0) return;
        // (Re-)anchor when Shift is first pressed mid-drag so the thumb stays
        // put and only subsequent movement is scaled.
        if (!fineAnchorRef.current) {
          fineAnchorRef.current = {
            clientY: event.clientY,
            value: latestValueRef.current,
          };
        }
        const anchor = fineAnchorRef.current;
        const deltaPixels = anchor.clientY - event.clientY; // up = positive
        const next = anchor.value + (deltaPixels / height) * FINE_DRAG_FACTOR;
        onChange(clamp(next));
        return;
      }

      // Shift released mid-drag → resume absolute tracking from the pointer.
      if (fineAnchorRef.current) grabOffsetRef.current = 0;
      fineAnchorRef.current = null;
      onChange(valueFromClientY(event.clientY - grabOffsetRef.current));
    },
    [onChange, valueFromClientY],
  );

  const finishDrag = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (!draggingRef.current) return;
      draggingRef.current = false;
      fineAnchorRef.current = null;
      setIsDragging(false);
      const target = trackRef.current;
      if (target?.hasPointerCapture(event.pointerId)) {
        target.releasePointerCapture(event.pointerId);
      }
      onCommit();
    },
    [onCommit],
  );

  // Keyboard support — Arrow up/down nudge by 1%, Home/End jump.
  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      let next: number | null = null;
      if (event.key === "ArrowUp" || event.key === "ArrowRight") {
        next = clamp(value + 0.01);
      } else if (event.key === "ArrowDown" || event.key === "ArrowLeft") {
        next = clamp(value - 0.01);
      } else if (event.key === "Home") {
        next = 0;
      } else if (event.key === "End") {
        next = 1;
      }
      if (next === null) return;
      event.preventDefault();
      onChange(next);
    },
    [onChange, value],
  );

  const handleKeyUp = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (isStepperKey(event.key)) onCommit();
    },
    [onCommit],
  );

  const fillPct = (value * 100).toFixed(2);
  return (
    <div
      ref={trackRef}
      className="lt-compact-mixer-fader"
      role="slider"
      tabIndex={0}
      aria-label={ariaLabel}
      aria-valuemin={0}
      aria-valuemax={1}
      aria-valuenow={value}
      aria-orientation="vertical"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={finishDrag}
      onPointerCancel={finishDrag}
      onDoubleClick={onDoubleClick}
      onKeyDown={handleKeyDown}
      onKeyUp={handleKeyUp}
    >
      <div
        className="lt-compact-mixer-fader-thumb"
        style={{ bottom: `${fillPct}%` }}
        aria-hidden="true"
      />
      {isDragging ? (
        <div
          className="lt-compact-mixer-fader-tooltip"
          style={{ bottom: `${fillPct}%` }}
        >
          {formatValue(value)}
        </div>
      ) : null}
    </div>
  );
}

/** The console fader, exported for the Setlist console's Click, Guide and
 * Master strips so every strip of the app shares one fader. */
export const CompactVerticalFader = memo(CompactVerticalFaderComponent);

function effectiveBool(
  optimistic: boolean | undefined,
  fallback: boolean,
): boolean {
  return optimistic ?? fallback;
}

function effectiveNumber(
  optimistic: number | undefined,
  fallback: number,
): number {
  return optimistic ?? fallback;
}

/** Pan value formatter for the drag tooltip: "C" at centre, "L 50" /
 * "R 32" otherwise. The numeric value is the percent of the half-range, so
 * pan = -0.5 reads as "L 50". Matches the convention used by Ableton's
 * pan tooltip. */
function formatPan(value: number): string {
  if (Math.abs(value) < 0.001) return "C";
  const side = value < 0 ? "L" : "R";
  const magnitude = Math.round(Math.abs(value) * 100);
  return `${side} ${magnitude}`;
}

/** Volume formatter for the vertical-fader tooltip. The fader runs in
 * *position* space [0,1]; show the dB value at that position (0 dB = unity). */
function formatVolume(position: number): string {
  return `${formatDb(positionToDb(position, TRACK_FADER_SCALE))} dB`;
}

function isStepperKey(key: string) {
  return (
    key === "ArrowUp" ||
    key === "ArrowDown" ||
    key === "ArrowLeft" ||
    key === "ArrowRight" ||
    key === "PageUp" ||
    key === "PageDown" ||
    key === "Home" ||
    key === "End"
  );
}

// Suppress unused-import lint for the optimistic-state type.
export type { OptimisticMixState };
