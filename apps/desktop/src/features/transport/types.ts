import type { ClipSummary, MidiBinding } from "@libretracks/shared/models";
import type { OptimisticMixState } from "./store";

export type NativeDropCoordinateMode =
  | "raw"
  | "raw/dpr"
  | "minus-webview"
  | "minus-webview/dpr";

export type NativeClientPointCandidate = {
  label: NativeDropCoordinateMode;
  clientX: number;
  clientY: number;
};

export type NativeDropDebugRect = {
  left: number;
  right: number;
  top: number;
  bottom: number;
  width: number;
  height: number;
};

export type TimelineDropGeometry = {
  targetElement: HTMLElement;
  targetTrackId: string | null;
  viewportBounds: DOMRect;
  viewportX: number;
  rawSeconds: number;
  snappedSeconds: number;
  dropSeconds: number;
  rawLeftPx: number;
  rawClientX: number;
  snappedLeftPx: number;
  snappedClientX: number;
  previewLeftPx: number;
  previewClientX: number;
  snapApplied: boolean;
};

export type NativeDropCandidateDebug = {
  label: NativeDropCoordinateMode;
  clientX: number;
  clientY: number;
  elementFromPoint: string | null;
  laneBounds: NativeDropDebugRect | null;
  rulerBounds: NativeDropDebugRect | null;
  dropSeconds: number | null;
  rawSeconds: number | null;
  snappedSeconds: number | null;
  rawLeftPx: number | null;
  rawClientX: number | null;
  snappedLeftPx: number | null;
  snappedClientX: number | null;
  previewLeftPx: number | null;
  previewClientX: number | null;
  rawDeltaPx: number | null;
  snapDeltaPx: number | null;
  snapApplied: boolean;
  score: number;
  isOverTimeline: boolean;
  targetTrackId: string | null;
};

export type ContextMenuAction = {
  label: string;
  disabled?: boolean;
  swatch?: string;
  /** Display-ready keyboard shortcut shown right-aligned, Reaper-style. */
  shortcut?: string;
  /** Category heading the entry is listed under. Consecutive entries with
   * the same section form one group; a change of section draws a divider
   * (and the heading, when there is one). See menus/menuSections. */
  section?: string;
  /** Entries of a flyout that opens beside this row (desktop). `onSelect`
   * still opens the same entries as a replacement menu, which is what phones
   * and the Setlist handlers use. See menus/menuSections `submenuAction`. */
  submenu?: ContextMenuAction[];
  onSelect: () => void | Promise<void>;
};

export type ContextMenuState = {
  x: number;
  y: number;
  title: string;
  actions: ContextMenuAction[];
} | null;

export type ClipDragMember = {
  clipId: string;
  originSeconds: number;
  previewSeconds: number;
  /**
   * Track the clip lived on when the drag started. Combined with the drag's
   * `trackRowDelta` it yields the member's preview track while dragging
   * vertically and the commit-time `targetTrackId`.
   */
  originTrackId: string;
};

export type ClipSnapAnchorKind =
  | "playhead"
  | "section"
  | "region-start"
  | "region-end"
  | "clip-start"
  | "clip-end";

export type ClipSnapAnchor = {
  seconds: number;
  kind: ClipSnapAnchorKind;
};

export type ClipDragState = {
  /**
   * Primary clip the user clicked on — used for the click-seek preview and as
   * the label/anchor in status messages. Always included in `members`.
   */
  clipId: string;
  pointerId: number;
  originSeconds: number;
  previewSeconds: number;
  clickSeekSeconds: number;
  startClientX: number;
  /**
   * Pointer Y at drag start. With the uniform track height it converts cursor
   * vertical movement into a whole-row delta (`trackRowDelta`).
   */
  startClientY: number;
  /** CSS zoom / layout scale captured at drag start. Pointer deltas are in
   * client pixels; timeline math expects layout pixels. */
  pointerScaleX: number;
  pointerScaleY: number;
  /**
   * Number of track rows the group has shifted vertically (negative = up).
   * Driven by the primary clip and applied uniformly to every member so the
   * relative vertical spacing of a multi-selection is preserved. Clamped so no
   * member lands outside the track list or on a folder lane.
   */
  trackRowDelta: number;
  hasMoved: boolean;
  /**
   * All clips that should follow the drag — at least the primary clip. When
   * the user clicks an already-selected clip with other selected siblings,
   * they all travel together using the same delta as the primary.
   */
  members: ClipDragMember[];
  /**
   * Snap targets computed once at drag start: playhead, section markers,
   * region edges, and the edges of any clip that is NOT part of this drag.
   * Used during the drag when the user holds Ctrl/Cmd to magnet onto a
   * fixed point in the timeline.
   */
  snapAnchors: ClipSnapAnchor[];
  /**
   * The anchor the group is currently magneted to (within the snap radius)
   * while Ctrl is held during the drag. Drives the visual indicator.
   */
  activeSnapAnchor: ClipSnapAnchor | null;
} | null;

export type PlayheadDragState = {
  pointerId: number;
  currentSeconds: number;
} | null;

/** Sidebar folds in Settings: tabs of one group open and close together. */
export type SettingsTabGroup = "general" | "midi";

export type SettingsTab =
  | "audio"
  | "midi"
  | "general"
  | "theme"
  | "timeline"
  | "playback"
  | "editing"
  | "storage"
  | "system"
  | "shortcuts"
  | "midiLearn"
  | "diagnostics"
  | "video"
  | "redundancy"
  | "lyrics"
  | "mcp";

export type TrackDropState = {
  targetTrackId: string;
  mode: "before" | "after" | "inside-folder";
} | null;

export type TrackDragState = {
  trackId: string;
  pointerId: number;
  startClientX: number;
  startClientY: number;
  pointerScaleX: number;
  pointerScaleY: number;
  currentClientY: number;
  currentClientX: number;
  isDragging: boolean;
  rowElement: HTMLDivElement | null;
  headerElement: HTMLDivElement | null;
  /** Where the drag originated. "daw" routes the visuals through the
   * vertical track-row pipeline (translate3d on Y, drop indicator on
   * lt-track-lane-row/lt-track-header-row). "compact" routes them
   * through the horizontal mixer pipeline (translate3d on X, drop
   * indicator on lt-compact-mixer-strip). "setlist" is the Setlist view's
   * track list: rows measured from the DOM like the mixer, on Y. */
  originSurface: "daw" | "compact" | "setlist";
} | null;

export type TimelinePanState = {
  pointerId: number;
  startClientX: number;
  pointerScaleX: number;
  originCameraX: number;
  previewSeconds: number;
  hasMoved: boolean;
} | null;

export type TimelineRangeSelection = {
  startSeconds: number;
  endSeconds: number;
};

export type LiveClipMoveState = {
  inFlight: boolean;
  queuedSeconds: number | null;
};

export type LiveTrackMixRequestState = {
  inFlight: boolean;
  queuedKeys: Set<keyof OptimisticMixState>;
  lastSentAt: number;
};

export type SidebarTab = "library" | "cues";

export type MidiLearnCommand = {
  key: string;
  labelKey: string;
};

export type MidiLearnCommandRow = {
  key: string;
  label: string;
  binding: MidiBinding | null;
};

export type MidiLearnFeedback = {
  key: string;
  binding: MidiBinding;
};

export type LibraryAssetDragPayload = {
  file_path: string;
  durationSeconds: number;
};

export type LibraryDropLayout = "horizontal" | "vertical";

export type LibraryClipPreviewState = {
  trackId: string | null;
  filePath: string;
  label: string;
  timelineStartSeconds: number;
  durationSeconds: number;
  rowOffset: number;
};

export type LibraryDragHoverState = {
  clientX: number;
  clientY: number;
  ctrlKey: boolean;
  metaKey: boolean;
  payload: LibraryAssetDragPayload[];
  targetTrackId: string | null;
  /** Mirrors InternalLibraryPointerDrag.folderName so the live preview picks
   * the same layout the drop will actually use. */
  isFolderDrag?: boolean;
};

export type InternalLibraryPointerDrag = {
  id: string;
  payload: LibraryAssetDragPayload[];
  /**
   * Set when the drag started from a library folder header rather than from
   * individual assets. Dropping one of these on empty timeline creates a song
   * named after the folder wrapping every asset it holds; dropping it over an
   * existing song is rejected outright (see handleInternalLibraryPointerUp).
   * Undefined for ordinary asset drags, which keep the old behaviour.
   */
  folderName?: string;
  origin: {
    x: number;
    y: number;
  };
  current: {
    x: number;
    y: number;
  };
  isDragging: boolean;
  hover:
    | {
        kind: "timeline";
        dropSeconds: number;
        targetTrackId: string | null;
        layout: LibraryDropLayout;
      }
    | {
        kind: "library-folder";
        folderPath: string | null;
      }
    | null;
};

export type LibraryDragAutoScrollState = {
  frameId: number | null;
  horizontalVelocity: number;
  verticalVelocity: number;
};

export type OptimisticClipOperation = {
  id: string;
  clearAfterProjectRevision: number | null;
  clips: ClipSummary[];
};

export type TransportAnchorMeta = {
  snapshotKey: string;
  anchorPositionSeconds: number;
  emittedAtUnixMs: number;
};

export type NativeDroppedFile = File & {
  path?: string;
};
