// Central registry of keyboard-shortcut actions.
//
// This is the single source of truth for "what commands exist and what their
// default key is". The dispatcher (TimelineKeyboardShortcuts) maps an actionId
// to a handler; the shortcuts panel lists these definitions; the keybinding
// store merges user overrides on top of the `defaultBinding`s here.
//
// IMPORTANT: the default bindings below mirror exactly what the app shipped
// with before the registry existed, so introducing the registry is a pure
// refactor with no behavioural change. New shortcuts (split clip = "S",
// select-all, nudge) are added explicitly and called out.
//
// Out of scope on purpose: the marker/region jumps on 1–9 / Shift+1–9. Those
// are *dynamic* (they resolve against the current song's markers/regions), so
// they stay in the dispatcher rather than being editable rows. The panel shows
// them as fixed/informational.

export type ShortcutGroup =
  | "transport"
  | "live"
  | "edit"
  | "view"
  | "project"
  | "navigation"
  | "video"
  | "setlist"
  | "rhythm";

export type ShortcutActionId =
  // transport
  | "transport.playPause"
  | "transport.stop"
  | "transport.fadeOutStop"
  | "transport.gotoStart"
  // live
  | "live.previousSong"
  | "live.nextSong"
  | "live.toggleVamp"
  | "live.toggleMetronome"
  | "live.toggleVoiceGuide"
  | "live.markerJumpImmediate"
  | "live.markerJumpAfterBars"
  | "live.markerJumpNextMarker"
  | "live.markerJumpNextSection"
  | "live.markerJumpNextCue"
  // edit
  | "edit.splitClip"
  | "edit.splitSong"
  | "edit.copy"
  | "edit.paste"
  | "edit.duplicate"
  | "edit.delete"
  | "edit.rename"
  | "edit.undo"
  | "edit.redo"
  | "edit.redoAlt"
  | "edit.selectAll"
  | "edit.nudgeLeft"
  | "edit.nudgeRight"
  | "edit.createMarker"
  // project
  | "project.save"
  | "project.saveAs"
  // view
  | "view.toggleViewMode"
  | "view.toggleViewModeBackward"
  | "view.zoomIn"
  | "view.zoomOut"
  | "view.zoomReset"
  | "view.toggleFullscreen"
  | "view.toggleMidiMap"
  | "view.setlist"
  | "view.settings"
  // navigation
  | "nav.cancelOrClear"
  // video (paso 13)
  | "video.black"
  | "video.fadeBlack"
  | "video.idle"
  | "video.toggleOutput"
  // Setlist view, performance only (plan setlist-view, paso 19)
  | "setlist.previousSection"
  | "setlist.nextSection"
  | "setlist.previousSong"
  | "setlist.nextSong"
  | "setlist.confirmJump"
  // Ritmo (plan drum-loops, paso 10)
  | "rhythm.loopToggle"
  | "rhythm.variationA"
  | "rhythm.variationB"
  | "rhythm.variationC"
  | "rhythm.variationD"
  | "rhythm.stopAllPads"
  | "rhythm.pad1"
  | "rhythm.pad2"
  | "rhythm.pad3"
  | "rhythm.pad4"
  | "rhythm.pad5"
  | "rhythm.pad6"
  | "rhythm.pad7"
  | "rhythm.pad8"
  | "rhythm.pad9"
  | "rhythm.pad10"
  | "rhythm.pad11"
  | "rhythm.pad12";

/**
 * Where an action listens. Global actions (no scope) work in every view; a
 * scoped one only while that context is on screen, and there it wins over a
 * global action on the same key. That is how the Setlist's arrows can share
 * ←/→ with the clip nudge: in Setlist performance nothing is being edited.
 */
export type ShortcutScope = "setlist";

export type ShortcutActionDef = {
  id: ShortcutActionId;
  group: ShortcutGroup;
  /** i18n key for the action's display name (under `shortcuts.action.*`). */
  labelKey: string;
  /** Canonical default binding, or null when the action ships unbound. */
  defaultBinding: string | null;
  /**
   * When false, the action is shown in the panel as informational/fixed and is
   * NOT dispatched by the timeline key handler — it's owned by another listener
   * (e.g. the app-level UI-zoom shortcuts in App.tsx, which also accept "+"/"_"
   * variants that don't fit the canonical binding form). Defaults to true.
   */
  editable?: boolean;
  /** Context the action is limited to; omitted = global. */
  scope?: ShortcutScope;
};

export const SHORTCUT_ACTIONS: ShortcutActionDef[] = [
  // --- Transport ---------------------------------------------------------
  {
    id: "transport.playPause",
    group: "transport",
    labelKey: "shortcuts.action.playPause",
    defaultBinding: "Space",
  },
  {
    id: "transport.stop",
    group: "transport",
    labelKey: "shortcuts.action.stop",
    defaultBinding: "Shift+Space",
  },
  {
    // No default key: neither Ableton nor Playback ship one, and a stray
    // press would fade the show out.
    id: "transport.fadeOutStop",
    group: "transport",
    labelKey: "shortcuts.action.fadeOutStop",
    defaultBinding: null,
  },
  {
    id: "transport.gotoStart",
    group: "transport",
    labelKey: "shortcuts.action.gotoStart",
    defaultBinding: "Home",
  },

  // --- Live ----------------------------------------------------------------
  // The live actions MIDI can already trigger, for a keyboard or a pedal that
  // types keys. No default keys: a stray press would be heard by the band.
  {
    id: "live.previousSong",
    group: "live",
    labelKey: "shortcuts.action.livePreviousSong",
    defaultBinding: null,
  },
  {
    id: "live.nextSong",
    group: "live",
    labelKey: "shortcuts.action.liveNextSong",
    defaultBinding: null,
  },
  {
    id: "live.toggleVamp",
    group: "live",
    labelKey: "shortcuts.action.liveToggleVamp",
    defaultBinding: null,
  },
  {
    id: "live.toggleMetronome",
    group: "live",
    labelKey: "shortcuts.action.liveToggleMetronome",
    defaultBinding: null,
  },
  {
    id: "live.toggleVoiceGuide",
    group: "live",
    labelKey: "shortcuts.action.liveToggleVoiceGuide",
    defaultBinding: null,
  },
  {
    id: "live.markerJumpImmediate",
    group: "live",
    labelKey: "shortcuts.action.liveMarkerJumpImmediate",
    defaultBinding: null,
  },
  {
    id: "live.markerJumpAfterBars",
    group: "live",
    labelKey: "shortcuts.action.liveMarkerJumpAfterBars",
    defaultBinding: null,
  },
  {
    id: "live.markerJumpNextMarker",
    group: "live",
    labelKey: "shortcuts.action.liveMarkerJumpNextMarker",
    defaultBinding: null,
  },
  {
    id: "live.markerJumpNextSection",
    group: "live",
    labelKey: "shortcuts.action.liveMarkerJumpNextSection",
    defaultBinding: null,
  },
  {
    id: "live.markerJumpNextCue",
    group: "live",
    labelKey: "shortcuts.action.liveMarkerJumpNextCue",
    defaultBinding: null,
  },

  // --- Edit --------------------------------------------------------------
  {
    // NEW: split the selected clip(s) at the playhead. Mirrors splitSong's
    // Shift+S but for a single clip on plain S, as requested.
    id: "edit.splitClip",
    group: "edit",
    labelKey: "shortcuts.action.splitClip",
    defaultBinding: "S",
  },
  {
    id: "edit.splitSong",
    group: "edit",
    labelKey: "shortcuts.action.splitSong",
    defaultBinding: "Shift+S",
  },
  {
    id: "edit.copy",
    group: "edit",
    labelKey: "shortcuts.action.copy",
    defaultBinding: "Ctrl+C",
  },
  {
    id: "edit.paste",
    group: "edit",
    labelKey: "shortcuts.action.paste",
    defaultBinding: "Ctrl+V",
  },
  {
    id: "edit.duplicate",
    group: "edit",
    labelKey: "shortcuts.action.duplicate",
    defaultBinding: "Ctrl+D",
  },
  {
    id: "edit.delete",
    group: "edit",
    labelKey: "shortcuts.action.delete",
    defaultBinding: "Delete",
  },
  {
    // Rename the selected song / track / marker (whichever is selected).
    id: "edit.rename",
    group: "edit",
    labelKey: "shortcuts.action.rename",
    defaultBinding: "F2",
  },
  {
    id: "edit.undo",
    group: "edit",
    labelKey: "shortcuts.action.undo",
    defaultBinding: "Ctrl+Z",
  },
  {
    id: "edit.redo",
    group: "edit",
    labelKey: "shortcuts.action.redo",
    defaultBinding: "Ctrl+Shift+Z",
  },
  {
    id: "edit.redoAlt",
    group: "edit",
    labelKey: "shortcuts.action.redoAlt",
    defaultBinding: "Ctrl+Y",
  },
  {
    // NEW: select every clip in the project.
    id: "edit.selectAll",
    group: "edit",
    labelKey: "shortcuts.action.selectAll",
    defaultBinding: "Ctrl+A",
  },
  {
    // NEW: nudge selected clip(s) left by one snap subdivision.
    id: "edit.nudgeLeft",
    group: "edit",
    labelKey: "shortcuts.action.nudgeLeft",
    defaultBinding: "ArrowLeft",
  },
  {
    // NEW: nudge selected clip(s) right by one snap subdivision.
    id: "edit.nudgeRight",
    group: "edit",
    labelKey: "shortcuts.action.nudgeRight",
    defaultBinding: "ArrowRight",
  },
  {
    // A marker at the playhead, also while playing.
    id: "edit.createMarker",
    group: "edit",
    labelKey: "shortcuts.action.createMarker",
    defaultBinding: null,
  },

  // --- Project -----------------------------------------------------------
  {
    id: "project.save",
    group: "project",
    labelKey: "shortcuts.action.save",
    defaultBinding: "Ctrl+S",
  },
  {
    id: "project.saveAs",
    group: "project",
    labelKey: "shortcuts.action.saveAs",
    defaultBinding: "Ctrl+Shift+S",
  },

  // --- View --------------------------------------------------------------
  {
    id: "view.toggleViewMode",
    group: "view",
    labelKey: "shortcuts.action.toggleViewMode",
    defaultBinding: "Tab",
  },
  {
    id: "view.toggleViewModeBackward",
    group: "view",
    labelKey: "shortcuts.action.toggleViewModeBackward",
    defaultBinding: "Shift+Tab",
  },
  {
    // Owned by the app-level handler in App.tsx (accepts Ctrl + "="/"+"),
    // shown here for discoverability but not editable.
    id: "view.zoomIn",
    group: "view",
    labelKey: "shortcuts.action.zoomIn",
    defaultBinding: "Ctrl+=",
    editable: false,
  },
  {
    id: "view.zoomOut",
    group: "view",
    labelKey: "shortcuts.action.zoomOut",
    defaultBinding: "Ctrl+-",
    editable: false,
  },
  {
    id: "view.zoomReset",
    group: "view",
    labelKey: "shortcuts.action.zoomReset",
    defaultBinding: "Ctrl+0",
    editable: false,
  },
  {
    // New: F11 is the fullscreen key in every browser and most Windows apps.
    id: "view.toggleFullscreen",
    group: "view",
    labelKey: "shortcuts.action.toggleFullscreen",
    defaultBinding: "F11",
  },
  {
    // New: Ableton's MIDI Map mode key (plan midi-controllers, paso 05).
    id: "view.toggleMidiMap",
    group: "view",
    labelKey: "shortcuts.action.toggleMidiMap",
    defaultBinding: "Ctrl+M",
  },
  {
    // Jump straight to the Setlist view. Unbound by default: Tab already
    // cycles the views and every free letter is a future collision.
    id: "view.setlist",
    group: "view",
    labelKey: "shortcuts.action.openSetlist",
    defaultBinding: null,
  },

  {
    // New: the settings key on macOS (Cmd+,), and Ctrl+, in many Windows and
    // Linux apps.
    id: "view.settings",
    group: "view",
    labelKey: "shortcuts.action.openSettings",
    defaultBinding: "Ctrl+,",
  },

  // --- Navigation --------------------------------------------------------
  {
    id: "nav.cancelOrClear",
    group: "navigation",
    labelKey: "shortcuts.action.cancelOrClear",
    defaultBinding: "Escape",
  },

  // --- Video (paso 13) -----------------------------------------------------
  {
    // New: emergency black on the projector. "B" was free.
    id: "video.black",
    group: "video",
    labelKey: "shortcuts.action.videoBlack",
    defaultBinding: "B",
  },
  {
    id: "video.fadeBlack",
    group: "video",
    labelKey: "shortcuts.action.videoFadeBlack",
    defaultBinding: null,
  },
  {
    id: "video.idle",
    group: "video",
    labelKey: "shortcuts.action.videoIdle",
    defaultBinding: null,
  },
  {
    id: "video.toggleOutput",
    group: "video",
    labelKey: "shortcuts.action.videoToggleOutput",
    defaultBinding: null,
  },

  // --- Ritmo (plan drum-loops, paso 10) ----------------------------------
  // Solo arrancar/parar el loop y las variaciones de todas las filas traen
  // tecla; los pads se asignan a mano.
  {
    id: "rhythm.loopToggle",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmLoopToggle",
    defaultBinding: "Alt+L",
  },
  {
    id: "rhythm.variationA",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmVariationA",
    defaultBinding: "Alt+1",
  },
  {
    id: "rhythm.variationB",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmVariationB",
    defaultBinding: "Alt+2",
  },
  {
    id: "rhythm.variationC",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmVariationC",
    defaultBinding: "Alt+3",
  },
  {
    id: "rhythm.variationD",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmVariationD",
    defaultBinding: "Alt+4",
  },
  {
    id: "rhythm.stopAllPads",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmStopAllPads",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad1",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad1",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad2",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad2",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad3",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad3",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad4",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad4",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad5",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad5",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad6",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad6",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad7",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad7",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad8",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad8",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad9",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad9",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad10",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad10",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad11",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad11",
    defaultBinding: null,
  },
  {
    id: "rhythm.pad12",
    group: "rhythm",
    labelKey: "shortcuts.action.rhythmPad12",
    defaultBinding: null,
  },

  // --- Setlist (paso 19) ---------------------------------------------------
  // Playback's "Live ReOrder": ←/→ walk the sections of the shown song with
  // a cursor, Enter jumps there, ↑/↓ change song. Only in performance (not
  // in Edit, where the arrows still nudge clips).
  {
    id: "setlist.previousSection",
    group: "setlist",
    labelKey: "shortcuts.action.setlistPreviousSection",
    defaultBinding: "ArrowLeft",
    scope: "setlist",
  },
  {
    id: "setlist.nextSection",
    group: "setlist",
    labelKey: "shortcuts.action.setlistNextSection",
    defaultBinding: "ArrowRight",
    scope: "setlist",
  },
  {
    id: "setlist.previousSong",
    group: "setlist",
    labelKey: "shortcuts.action.setlistPreviousSong",
    defaultBinding: "ArrowUp",
    scope: "setlist",
  },
  {
    id: "setlist.nextSong",
    group: "setlist",
    labelKey: "shortcuts.action.setlistNextSong",
    defaultBinding: "ArrowDown",
    scope: "setlist",
  },
  {
    id: "setlist.confirmJump",
    group: "setlist",
    labelKey: "shortcuts.action.setlistConfirmJump",
    defaultBinding: "Enter",
    scope: "setlist",
  },
];

const SCOPE_BY_ACTION = new Map<ShortcutActionId, ShortcutScope>(
  SHORTCUT_ACTIONS.flatMap((action) =>
    action.scope ? [[action.id, action.scope] as const] : [],
  ),
);

/** The scope an action listens in; `undefined` = global. */
export function shortcutScope(id: ShortcutActionId): ShortcutScope | undefined {
  return SCOPE_BY_ACTION.get(id);
}

/**
 * Global groups a scoped action may shadow while its context is on screen.
 * Editing does not happen in Setlist performance, so its keys are free there;
 * transport, view and navigation keys must keep working everywhere.
 */
export const SHADOWABLE_GROUPS: readonly ShortcutGroup[] = ["edit"];

export const SHORTCUT_GROUP_ORDER: ShortcutGroup[] = [
  "transport",
  "live",
  "edit",
  "project",
  "view",
  "navigation",
  "video",
  "setlist",
  "rhythm",
];

/** i18n key for a group heading (under `shortcuts.group.*`). */
export function shortcutGroupLabelKey(group: ShortcutGroup): string {
  return `shortcuts.group.${group}`;
}
