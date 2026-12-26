import { type MutableRefObject, useCallback, useEffect, useRef } from "react";
import type { SongView, TransportSnapshot } from "@libretracks/shared/models";
import {
  cancelMarkerJump,
  deleteClip,
  deleteClips,
  deleteTracks,
  pauseTransport,
  playTransport,
  redoAction,
  seekTransport,
  stopTransport,
  fadeOutAndStop,
  undoAction,
} from "../desktopApi";
import {
  isTextEntryTarget,
  keyboardDigit,
  resolveMarkerShortcut,
  resolveRegionShortcut,
} from "../helpers";
import type { ShortcutActionId } from "../keyboard/actions";
import { eventToBinding, legacyNonLatinBinding } from "../keyboard/keybinding";
import { useShortcutRunnerStore } from "../keyboard/shortcutRunnerStore";
import { VIDEO_SHORTCUT_HANDLERS } from "../video/videoLive";
import { numberKeySongId } from "../keyboard/numberKeySong";
import { RHYTHM_SHORTCUT_HANDLERS } from "../rhythm/rhythmShortcuts";
import {
  SETLIST_SHORTCUT_HANDLERS,
  clearSetlistSectionCursor,
  focusedControlOwnsKey,
  isSetlistKeyboardActive,
} from "../setlist/setlistKeyboard";
import { createLiveShortcutHandlers, type LiveControls } from "../keyboard/liveShortcuts";
import { toggleFullscreen } from "../window/fullscreen";
import {
  buildBindingIndex,
  resolveBindings,
  useKeybindingStore,
} from "../keyboard/keybindingStore";
import { useTimelineUIStore } from "../uiStore";

type TimelineKeyboardShortcutsProps = {
  runAction: (
    work: () => Promise<void>,
    options?: { busy?: boolean },
  ) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  /** Re-anchors the visual playhead to a snapshot the transport store may have
   * dropped as a duplicate. Needed because lastSeekPositionSeconds is a
   * position, not a counter: seeking twice to the same spot publishes nothing,
   * so the visual clock would keep extrapolating from the old anchor. */
  forcePlaybackVisualAnchor?: (snapshot: TransportSnapshot) => void;
  snapshotRef: MutableRefObject<TransportSnapshot | null>;
  song: SongView | null;
  /** The song under the playhead. The number keys jump within it unless the
   * view on screen shows another one (keyboard/numberKeySong). */
  activeRegionId: string | null;
  selectedClipId: string | null;
  /** Full multi-selection of clip ids. Used by Delete/Backspace so the
   * shortcut deletes every selected clip, not just the primary one. */
  selectedClipIds: string[];
  selectedTrackIds: string[];
  /** Currently selected song region (null when none). Used by Delete so a
   * selected song can be removed with the keyboard. */
  selectedRegionId: string | null;
  openTopMenu: "file" | null;
  setOpenTopMenu: (menu: "file" | null) => void;
  setSelectedClipId: (id: string | null) => void;
  clearSelection: () => void;
  clearSelections: (message: string) => void;
  copySelectedClips: () => boolean;
  duplicateSelectedClips: () => Promise<boolean>;
  pasteCopiedClips: () => Promise<boolean>;
  handleSaveProjectClick: () => void;
  handleSaveProjectAsClick: () => void;
  scheduleMarkerJumpWithGlobalMode: (
    markerId: string,
    markerName: string,
  ) => Promise<TransportSnapshot>;
  scheduleRegionJumpWithOptions: (
    regionId: string,
    regionName: string,
  ) => Promise<TransportSnapshot>;
  /** Split the song under the playhead in two (Shift+S). No-op if the cursor
   * isn't inside any song. */
  splitSongUnderCursor: () => Promise<void>;
  /** Split the selected clip(s) at the playhead (S). No-op when nothing is
   * selected or the cursor isn't inside the selection. */
  splitSelectedClipsUnderCursor: () => Promise<boolean>;
  /** Select every clip in the project (Ctrl+A). Returns false when empty. */
  selectAllClips: () => boolean;
  /** Nudge the selected clip(s) by one snap subdivision (Arrow keys). Returns
   * false when nothing is selected. */
  nudgeSelectedClips: (direction: -1 | 1) => Promise<boolean>;
  /** Delete the selected song region (with confirmation when it holds clips).
   * Invoked by Delete when no clip/track is selected. */
  deleteSelectedRegion: () => Promise<void>;
  /** Rename whatever is selected (song / track / marker). Prompts the user.
   * No-op when nothing renameable is selected. Invoked by F2. */
  renameSelected: () => Promise<void>;
  setStatus: (status: string) => void;
  t: (key: string, options?: Record<string, unknown>) => string;
  toggleViewMode: () => void;
  toggleViewModeBackward: () => void;
  /** Split/delete/duplicate for selected VIDEO clips (video/videoClipHandlers).
   * Each returns whether a video selection handled the key; the audio action
   * still runs for any selected audio clips. */
  /** Supr y Ctrl+D sobre una seleccion multiple de marcas (rulerMarkers/). */
  rulerMarkers?: {
    deleteSelected: () => boolean;
    duplicateSelected: () => boolean;
  };
  /** Ctrl+D on MIDI clips / cues selected with Ctrl/Cmd+click (timelineItems/). */
  timelineItems?: {
    duplicateSelected: () => boolean;
    deleteSelected: () => boolean;
  };
  /** Vamp, click, guide, songs and jump modes (keyboard/liveShortcuts). */
  liveControls?: LiveControls;
  /** Opens or closes Settings, as its side bar button does. */
  toggleSettings?: () => void;
  videoEdits?: {
    splitSelected: () => Promise<boolean>;
    deleteSelected: () => boolean;
    duplicateSelected: () => boolean;
  };
};

/**
 * Evento sintetico para disparar una accion desde un boton. Los handlers solo
 * leen `shift`/`repeat` y llaman a `preventDefault`, asi que un KeyboardEvent
 * vacio les vale y no hay que duplicar su cuerpo.
 */
const SYNTHETIC_ACTIVATION = () => new KeyboardEvent("keydown");

export function useTimelineKeyboardShortcuts({
  runAction,
  applyPlaybackSnapshot,
  forcePlaybackVisualAnchor,
  snapshotRef,
  song,
  activeRegionId,
  selectedClipId,
  selectedClipIds,
  selectedTrackIds,
  selectedRegionId,
  openTopMenu,
  setOpenTopMenu,
  setSelectedClipId,
  clearSelection,
  clearSelections,
  copySelectedClips,
  duplicateSelectedClips,
  pasteCopiedClips,
  handleSaveProjectClick,
  handleSaveProjectAsClick,
  scheduleMarkerJumpWithGlobalMode,
  scheduleRegionJumpWithOptions,
  splitSongUnderCursor,
  splitSelectedClipsUnderCursor,
  selectAllClips,
  nudgeSelectedClips,
  deleteSelectedRegion,
  renameSelected,
  setStatus,
  t,
  toggleViewMode,
  toggleViewModeBackward,
  rulerMarkers,
  timelineItems,
  videoEdits,
  liveControls,
  toggleSettings,
}: TimelineKeyboardShortcutsProps) {
  const videoEditsRef = useRef(videoEdits);
  videoEditsRef.current = videoEdits;
  const liveControlsRef = useRef(liveControls);
  liveControlsRef.current = liveControls;
  const toggleSettingsRef = useRef(toggleSettings);
  toggleSettingsRef.current = toggleSettings;
  const rulerMarkersRef = useRef(rulerMarkers);
  rulerMarkersRef.current = rulerMarkers;
  const timelineItemsRef = useRef(timelineItems);
  timelineItemsRef.current = timelineItems;
  // Kept in a ref, not the effect's dep array: it closes over per-render
  // values in the panel, so listing it would re-register the key listener on
  // every render.
  const forceVisualAnchorRef = useRef(forcePlaybackVisualAnchor);
  useEffect(() => {
    forceVisualAnchorRef.current = forcePlaybackVisualAnchor;
  });

  // Subscribe to the user's binding overrides so a remap in the shortcuts
  // panel takes effect immediately (the effect re-runs when this changes).
  // Las mismas acciones, alcanzables sin teclado: la barra de acciones tactil
  // dispara por id en vez de reimplementar borrar/duplicar/cortar.
  const handlersRef = useRef<Record<
    ShortcutActionId,
    (event: KeyboardEvent) => void
  > | null>(null);
  const runShortcutAction = useCallback((action: ShortcutActionId) => {
    handlersRef.current?.[action]?.(SYNTHETIC_ACTIVATION());
  }, []);
  // The same runner for components it is not passed to (lyrics full screen).
  useEffect(() => {
    useShortcutRunnerStore.setState({ run: runShortcutAction });
    return () => {
      if (useShortcutRunnerStore.getState().run === runShortcutAction) {
        useShortcutRunnerStore.setState({ run: null });
      }
    };
  }, [runShortcutAction]);

  const overrides = useKeybindingStore((state) => state.overrides);

  useEffect(() => {
    // Resolve the effective action → binding map and its reverse index once
    // per override change, not on every keystroke.
    const resolvedBindings = resolveBindings(overrides);
    const bindingToAction = buildBindingIndex(resolvedBindings);
    // Setlist performance keys (paso 19): consulted first while that view is
    // on screen and not editing, so ←/→ there walk sections, not nudge.
    const setlistBindingToAction = buildBindingIndex(resolvedBindings, "setlist");

    // ---- One handler per configurable action. These wrap exactly the
    // behaviour the app shipped before the keybinding registry existed, so
    // the refactor is behaviour-preserving for the default bindings. The
    // dispatcher looks the pressed chord up in `bindingToAction` and calls
    // the matching entry here. `event` is passed so handlers can read
    // shift/repeat and call preventDefault.
    const handlers: Record<
      ShortcutActionId,
      (event: KeyboardEvent) => void
    > = {
      "transport.playPause": (event) => {
        event.preventDefault();
        void runAction(async () => {
          if (snapshotRef.current?.playbackState === "playing") {
            const nextSnapshot = await pauseTransport();
            applyPlaybackSnapshot(nextSnapshot);
            setStatus(t("transport.status.playbackPaused"));
            return;
          }
          const nextSnapshot = await playTransport();
          applyPlaybackSnapshot(nextSnapshot);
          setStatus(t("transport.status.playbackStarted"));
        });
      },
      "transport.stop": (event) => {
        event.preventDefault();
        void runAction(async () => {
          const nextSnapshot = await stopTransport();
          applyPlaybackSnapshot(nextSnapshot);
          setStatus(t("transport.status.playbackStopped"));
        });
      },
      "transport.fadeOutStop": (event) => {
        event.preventDefault();
        void runAction(async () => {
          applyPlaybackSnapshot(await fadeOutAndStop());
        });
      },
      "transport.gotoStart": (event) => {
        event.preventDefault();
        void runAction(async () => {
          const nextSnapshot = await seekTransport(0);
          applyPlaybackSnapshot(nextSnapshot);
          // Pressing Home twice seeks to a position the backend already
          // reports as its last seek, so the store drops the snapshot as a
          // duplicate and the subscriber that re-anchors never runs.
          forceVisualAnchorRef.current?.(nextSnapshot);
          setStatus(t("transport.status.movedToStart"));
        });
      },
      "project.save": (event) => {
        event.preventDefault();
        handleSaveProjectClick();
      },
      "project.saveAs": (event) => {
        event.preventDefault();
        handleSaveProjectAsClick();
      },
      "edit.splitSong": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        void splitSongUnderCursor();
      },
      "edit.splitClip": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        void (async () => {
          const videoHandled = (await videoEditsRef.current?.splitSelected()) ?? false;
          if (!videoHandled || selectedClipIds.length > 0) {
            await splitSelectedClipsUnderCursor();
          }
        })();
      },
      "edit.copy": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        if (copySelectedClips()) {
          setStatus(t("transport.status.clipsCopied"));
        }
      },
      "edit.paste": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        void runAction(async () => {
          if (await pasteCopiedClips()) {
            setStatus(t("transport.status.clipsPasted"));
          }
        });
      },
      "edit.duplicate": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        if (videoEditsRef.current?.duplicateSelected() && selectedClipIds.length === 0) {
          return;
        }
        // Marcas de la regla: seleccionarlas suelta clips y pistas, asi que si
        // hay marcas elegidas son lo que se duplica.
        if (selectedClipIds.length === 0 && rulerMarkersRef.current?.duplicateSelected()) {
          return;
        }
        // Same for MIDI clips and cues: selecting them drops the other picks.
        if (selectedClipIds.length === 0 && timelineItemsRef.current?.duplicateSelected()) {
          return;
        }
        void runAction(async () => {
          if (await duplicateSelectedClips()) {
            setStatus(t("transport.status.clipsDuplicated"));
          }
        });
      },
      "edit.undo": (event) => {
        event.preventDefault();
        void runAction(async () => {
          const nextSnapshot = await undoAction();
          applyPlaybackSnapshot(nextSnapshot);
          setStatus(t("transport.status.actionUndone"));
        });
      },
      "edit.redo": (event) => {
        event.preventDefault();
        void runAction(async () => {
          const nextSnapshot = await redoAction();
          applyPlaybackSnapshot(nextSnapshot);
          setStatus(t("transport.status.actionRedone"));
        });
      },
      "edit.redoAlt": (event) => {
        event.preventDefault();
        void runAction(async () => {
          const nextSnapshot = await redoAction();
          applyPlaybackSnapshot(nextSnapshot);
          setStatus(t("transport.status.actionRedone"));
        });
      },
      "edit.selectAll": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        if (selectAllClips()) {
          setStatus(
            t("transport.status.allClipsSelected", {
              defaultValue: "Seleccionados todos los clips.",
            }),
          );
        }
      },
      "edit.nudgeLeft": (event) => {
        event.preventDefault();
        void nudgeSelectedClips(-1);
      },
      "edit.nudgeRight": (event) => {
        event.preventDefault();
        void nudgeSelectedClips(1);
      },
      "edit.delete": (event) => {
        event.preventDefault();
        // Selected video clips go first. With no audio clip also selected,
        // stop there: the fallbacks below would delete tracks or the song.
        if (videoEditsRef.current?.deleteSelected() && !selectedClipId && selectedClipIds.length === 0) {
          return;
        }
        if (
          selectedClipIds.length === 0 &&
          selectedTrackIds.length === 0 &&
          rulerMarkersRef.current?.deleteSelected()
        ) {
          return;
        }
        // MIDI clips / cues picked with Ctrl/Cmd or Shift+click.
        if (
          selectedClipIds.length === 0 &&
          selectedTrackIds.length === 0 &&
          timelineItemsRef.current?.deleteSelected()
        ) {
          return;
        }
        if (selectedClipIds.length > 1) {
          // Multi-clip deletion via the batched backend command — a single
          // engine sync + one snapshot reload + one history entry, instead of
          // N round-trips that made the UI feel sluggish on big selections.
          const idsToDelete = [...selectedClipIds];
          void runAction(async () => {
            const nextSnapshot = await deleteClips(idsToDelete);
            applyPlaybackSnapshot(nextSnapshot);
            setSelectedClipId(null);
            setStatus(
              t("transport.status.clipsDeleted", {
                count: idsToDelete.length,
                defaultValue: "Deleted {{count}} clips.",
              }),
            );
          });
        } else if (selectedClipId) {
          void runAction(async () => {
            const nextSnapshot = await deleteClip(selectedClipId);
            applyPlaybackSnapshot(nextSnapshot);
            setSelectedClipId(null);
            setStatus(t("transport.status.clipDeleted"));
          });
        } else if (selectedTrackIds.length > 0) {
          // Batched: one backend call deletes the whole selection in a single
          // engine sync + snapshot + history entry.
          const idsToDelete = [...selectedTrackIds];
          void runAction(async () => {
            const nextSnapshot = await deleteTracks(idsToDelete);
            applyPlaybackSnapshot(nextSnapshot);
            clearSelection();
            setStatus(
              t("transport.status.tracksDeleted", {
                count: idsToDelete.length,
              }),
            );
          });
        } else if (selectedRegionId) {
          // A song region is selected (clicked in the timeline) with no clip or
          // track selection — Delete removes the whole song. The callback
          // handles its own confirmation when the region still holds clips.
          void deleteSelectedRegion();
        }
      },
      "edit.rename": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        void renameSelected();
      },
      "view.toggleViewMode": (event) => {
        event.preventDefault();
        toggleViewMode();
      },
      "view.toggleViewModeBackward": (event) => {
        event.preventDefault();
        toggleViewModeBackward();
      },
      "nav.cancelOrClear": (event) => {
        event.preventDefault();
        if (useTimelineUIStore.getState().midiLearnMode !== null) {
          useTimelineUIStore.getState().setMidiLearnMode(null);
          return;
        }
        if (clearSetlistSectionCursor()) {
          return;
        }
        if (openTopMenu) {
          setOpenTopMenu(null);
          return;
        }
        if (snapshotRef.current?.pendingMarkerJump) {
          void runAction(async () => {
            const nextSnapshot = await cancelMarkerJump();
            applyPlaybackSnapshot(nextSnapshot);
            setStatus(t("transport.status.jumpCancelled"));
          });
          return;
        }
        clearSelections(t("transport.status.selectionsCleared"));
      },
      // UI-zoom actions are owned by the app-level handler in App.tsx (they
      // also accept "+"/"_" variants), so they have no dispatcher entry here.
      // They appear in the shortcuts panel as fixed/informational rows.
      "view.zoomIn": () => {},
      "view.zoomOut": () => {},
      "view.zoomReset": () => {},
      "view.toggleFullscreen": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        void toggleFullscreen();
      },
      "view.toggleMidiMap": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        const ui = useTimelineUIStore.getState();
        ui.setMidiLearnMode(ui.midiLearnMode === null ? "" : null);
      },
      "view.setlist": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        useTimelineUIStore.getState().setViewMode("setlist");
      },
      "view.settings": (event) => {
        event.preventDefault();
        if (event.repeat) {
          return;
        }
        toggleSettingsRef.current?.();
      },
      ...createLiveShortcutHandlers(() => liveControlsRef.current),
      ...VIDEO_SHORTCUT_HANDLERS,
      ...RHYTHM_SHORTCUT_HANDLERS,
      ...SETLIST_SHORTCUT_HANDLERS,
    };

    const onKeyDown = (event: KeyboardEvent) => {
      const legacy = legacyNonLatinBinding(event);
      const binding =
        legacy !== null &&
        (bindingToAction.has(legacy) || setlistBindingToAction.has(legacy))
          ? legacy
          : eventToBinding(event);
      if (binding === null) {
        return;
      }

      const typingTarget = isTextEntryTarget(event.target);
      const isSelectTarget =
        (event.target as HTMLElement | null)?.tagName === "SELECT";

      // Tab cycles DAW/Compact/Live forward and Shift+Tab cycles backward.
      // Neither shortcut runs while typing, so focus traversal still works in
      // inputs. Ctrl/Alt/Meta variants fall through to the browser/OS.
      if (binding === "Tab" || binding === "Shift+Tab") {
        if (typingTarget) {
          return;
        }
        const action = bindingToAction.get(binding);
        if (action) {
          handlers[action](event);
        }
        return;
      }

      // Space (play/pause or stop) must work even inside SELECT, but not while
      // typing in a text field — matching the original behaviour.
      if (binding === "Space" || binding === "Shift+Space") {
        if (typingTarget) {
          return;
        }
        const action = bindingToAction.get(binding);
        if (action) {
          handlers[action](event);
        }
        return;
      }

      // Marker (1-9) and region (Shift+1-9) jumps are dynamic — they resolve
      // against the current song's markers/regions, so they live here rather
      // than in the configurable registry. Resolve them before the generic
      // binding lookup. Skip while typing or focused in a SELECT.
      if (!typingTarget && !isSelectTarget) {
        const keyDigit = keyboardDigit(event);
        if (keyDigit !== null && !event.ctrlKey && !event.metaKey && !event.altKey) {
          event.preventDefault();
          if (event.shiftKey) {
            const region = song
              ? resolveRegionShortcut(song.regions, keyDigit)
              : null;
            if (!region) {
              setStatus(
                t("transport.status.noSongForDigit", { digit: keyDigit }),
              );
              return;
            }
            void runAction(async () => {
              await scheduleRegionJumpWithOptions(region.id, region.name);
            });
            return;
          }

          const songId = numberKeySongId() ?? activeRegionId;
          const marker = song
            ? resolveMarkerShortcut(
                song.sectionMarkers,
                keyDigit,
                song.regions.find((region) => region.id === songId) ?? null,
              )
            : null;
          if (!marker) {
            setStatus(
              t("transport.status.noMarkerForDigit", { digit: keyDigit }),
            );
            return;
          }
          void runAction(async () => {
            const pendingJump = snapshotRef.current?.pendingMarkerJump;
            if (pendingJump && pendingJump.targetMarkerId === marker.id) {
              const nextSnapshot = await cancelMarkerJump();
              applyPlaybackSnapshot(nextSnapshot);
              setStatus(
                t("transport.status.jumpCancelledDigit", { digit: keyDigit }),
              );
              return;
            }
            await scheduleMarkerJumpWithGlobalMode(marker.id, marker.name);
          });
          return;
        }
      }

      // Fullscreen types no character, so it has no reason to wait for the
      // focus to leave a text field.
      if (bindingToAction.get(binding) === "view.toggleFullscreen") {
        handlers["view.toggleFullscreen"](event);
        return;
      }

      // Settings opens from a text field too, unless the user moved it to a
      // key that types a character.
      if (
        binding.startsWith("Ctrl+") &&
        bindingToAction.get(binding) === "view.settings"
      ) {
        handlers["view.settings"](event);
        return;
      }

      // Generic configurable shortcuts. Everything past this point is ignored
      // while the user is typing or focused in a SELECT.
      if (typingTarget || isSelectTarget) {
        return;
      }

      if (isSetlistKeyboardActive()) {
        const setlistAction = setlistBindingToAction.get(binding);
        if (setlistAction && !focusedControlOwnsKey(binding, event.target)) {
          handlers[setlistAction](event);
          return;
        }
      }

      // Backspace is a permanent alias for the Delete action (clip/track
      // deletion). It isn't a separately bindable row — both keys always
      // delete, matching the app's long-standing behaviour.
      if (binding === "Backspace") {
        handlers["edit.delete"](event);
        return;
      }

      const action = bindingToAction.get(binding);
      if (action) {
        handlers[action](event);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    handlersRef.current = handlers;
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      handlersRef.current = null;
    };
  }, [
    overrides,
    applyPlaybackSnapshot,
    clearSelections,
    handleSaveProjectAsClick,
    handleSaveProjectClick,
    openTopMenu,
    runAction,
    scheduleMarkerJumpWithGlobalMode,
    scheduleRegionJumpWithOptions,
    splitSongUnderCursor,
    splitSelectedClipsUnderCursor,
    selectAllClips,
    nudgeSelectedClips,
    deleteSelectedRegion,
    renameSelected,
    selectedClipId,
    selectedClipIds,
    selectedTrackIds,
    selectedRegionId,
    song,
    activeRegionId,
    clearSelection,
    setOpenTopMenu,
    setSelectedClipId,
    setStatus,
    copySelectedClips,
    duplicateSelectedClips,
    pasteCopiedClips,
    snapshotRef,
    t,
    toggleViewMode,
    toggleViewModeBackward,
  ]);

  return { runShortcutAction };

}
