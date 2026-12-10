import { promptDialog } from "../../../shared/dialog/dialogService";
import { deleteTrack, updateTrack } from "../desktopApi";
import type { MidiClipSummary, TrackSummary } from "@libretracks/shared/models";
import type { MouseEvent as ReactMouseEvent } from "react";
import type { ContextMenuAction } from "../types";
import { menuSection } from "./menuSections";
import type { TimelineMenuDeps, ColorPickerPopoverState } from "./timelineMenus";
import { timelineItemHandlersFrom } from "../timelineItems/fromMenuDeps";
import { itemsForMenu } from "../timelineItems/timelineItemSelection";
import { saveItemsToCueLibrary } from "../cues/saveToCueLibrary";
import { exportTrackCues } from "../cues/saveToCueLibrary";

/**
 * Context menus and dialog openers for the MIDI feature.
 *
 * Split out of timelineMenus.ts, which is under a size budget: a MIDI track's
 * menu shares nothing with an audio track's (no clips to warn about on delete,
 * no folder nesting) so it was never going to fold into the audio builder.
 */
export function createMidiMenus(
  getDeps: () => TimelineMenuDeps,
  openColorMenu: (
    title: string,
    initialColor: string | null | undefined,
    onApply: (color: string | null) => Promise<void>,
  ) => void,
) {
/** Open the editor for a brand-new MIDI clip on `trackId` at `atSeconds`. */
function createMidiClipAt(trackId: string, atSeconds: number) {
  const d = getDeps();
  d.setMidiClipDraft({
    clipId: null,
    trackId,
    timelineStartSeconds: Math.max(0, atSeconds),
    name: d.t("transport.midi.trackDefaultName"),
    events: [],
  });
}

/** Open the editor for an existing MIDI clip. */
function editMidiClip(clip: MidiClipSummary) {
  getDeps().setMidiClipDraft({
    clipId: clip.id,
    trackId: clip.trackId,
    timelineStartSeconds: clip.timelineStartSeconds,
    name: clip.name,
    events: clip.events,
    lead: clip.lead ?? null,
  });
}

function midiClipContextMenu(clip: MidiClipSummary): ContextMenuAction[] {
  const d = getDeps();
  const { t } = d;
  // Right-click on one of several selected: duplicate/delete act on them all.
  const targets = itemsForMenu({ kind: "midi", id: clip.id });
  if (targets.length > 1) {
    return [
      {
        label: t("transport.timelineItems.duplicateCount", { count: targets.length }),
        shortcut: d.shortcutHint("edit.duplicate"),
        onSelect: () => timelineItemHandlersFrom(getDeps).duplicate(targets),
      },
      {
        label: t("cues.saveAsPack"),
        onSelect: () => saveItemsToCueLibrary(targets),
      },
      {
        label: t("transport.timelineItems.deleteCount", { count: targets.length }),
        onSelect: () => timelineItemHandlersFrom(getDeps).deleteItems(targets),
      },
    ];
  }
  return [
    {
      label: t("transport.midi.editClip"),
      onSelect: () => editMidiClip(clip),
    },
    {
      label: t("transport.timelineItems.duplicate"),
      shortcut: d.shortcutHint("edit.duplicate"),
      onSelect: () => timelineItemHandlersFrom(getDeps).duplicate([{ kind: "midi", id: clip.id }]),
    },
    {
      label: t("cues.saveToLibrary"),
      onSelect: () => saveItemsToCueLibrary([{ kind: "midi", id: clip.id }]),
    },
    {
      label: t("transport.midi.deleteClip"),
      onSelect: () => {
        void d.deleteMidiClip(clip.id);
      },
    },
  ];
}

/** Right-click on empty space of a MIDI lane: offer to add a clip there. */
function midiLaneContextMenu(
  trackId: string,
  atSeconds: number,
): ContextMenuAction[] {
  const d = getDeps();
  return [
    {
      label: d.t("transport.midi.addClip"),
      onSelect: () => createMidiClipAt(trackId, atSeconds),
    },
  ];
}

/**
 * Menu for a MIDI track. Deliberately NOT the audio menu: a MIDI track has
 * no clips to worry about when deleting, no folder nesting, and its useful
 * actions (add a message bundle, point it at a port) don't exist for audio.
 */
function midiTrackContextMenu(track: TrackSummary): ContextMenuAction[] {
  const d = getDeps();
  const { t } = d;
  return [
    ...menuSection(t("transport.menu.groups.midi"), [
      {
        label: t("transport.midi.addClip"),
        onSelect: () =>
          createMidiClipAt(track.id, d.displayPositionSecondsRef.current),
      },
      {
        label: t("transport.midi.routeModalTitle"),
        onSelect: () => d.openMidiRouteEditor(track.id),
      },
      {
        label: t("cues.export.track"),
        onSelect: () => exportTrackCues({ trackId: track.id }),
      },
      {
        label: track.midiEnabled === false
          ? t("transport.midi.enableTrack")
          : t("transport.midi.disableTrack"),
        onSelect: () => d.toggleMidiTrackEnabled(track.id),
      },
    ]),
    ...menuSection(t("transport.menu.groups.track"), [
      {
        label: t("common.rename"),
        shortcut: d.shortcutHint("edit.rename"),
        onSelect: async () => {
          const nextName = (
            await promptDialog(t("transport.prompt.trackRename"), track.name)
          )?.trim();
          if (!nextName) return;
          await d.runAction(async () => {
            const nextSnapshot = await updateTrack({
              trackId: track.id,
              name: nextName,
            });
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setStatus(t("transport.status.trackRenamed", { name: nextName }));
          });
        },
      },
      {
        label: t("transport.menu.selectColor"),
        swatch: track.color ?? undefined,
        onSelect: () =>
          openColorMenu(t("transport.menu.colorOf", { name: track.name }), track.color, (color) =>
            d.handleSetTrackColor(track, color).then(() => undefined),
          ),
      },
    ]),
    {
      label: t("common.delete"),
      onSelect: async () => {
        await d.runAction(async () => {
          const nextSnapshot = await deleteTrack(track.id);
          d.optimisticallyAppliedRevisionsRef.current.add(
            nextSnapshot.projectRevision,
          );
          d.applyPlaybackSnapshot(nextSnapshot);
          await d.refreshSongView();
          d.setStatus(
            t("transport.status.trackDeleted", { name: track.name }),
          );
        });
      },
    },
  ];
}


  /** Open the clip's menu at the pointer, the way the cue lane does. */
  function openMidiClipMenu(
    event: ReactMouseEvent<HTMLElement>,
    clip: MidiClipSummary,
  ) {
    getDeps().setContextMenu({
      x: event.clientX,
      y: event.clientY,
      title: clip.name || "MIDI",
      actions: midiClipContextMenu(clip),
    });
  }

  /** The timeline lane's MIDI callbacks, bundled as one prop. */
  const clipCallbacks = {
    onEdit: editMidiClip,
    onContextMenu: openMidiClipMenu,
    onMoveClip: (clipId: string, timelineStartSeconds: number, copy = false) =>
      moveMidiClip(clipId, timelineStartSeconds, null, copy),
  };

  /** Move a clip, optionally onto another MIDI track (one command). With
   * `copy` (Alt/Option at the drop) a copy lands there instead. */
  function moveMidiClip(
    clipId: string,
    timelineStartSeconds: number,
    targetTrackId: string | null = null,
    copy = false,
  ) {
    if (copy) {
      timelineItemHandlersFrom(getDeps).copyTo(
        { kind: "midi", id: clipId },
        timelineStartSeconds,
        targetTrackId,
      );
      return;
    }
    getDeps().moveMidiClip(clipId, timelineStartSeconds, targetTrackId);
  }

  /** The routing dialog (port and channel) of a MIDI track. */
  function openMidiRouteEditor(trackId: string) {
    getDeps().openMidiRouteEditor(trackId);
  }

  /** MIDI's answer to mute: the track sends or it doesn't. */
  function toggleMidiTrackEnabled(trackId: string) {
    getDeps().toggleMidiTrackEnabled(trackId);
  }

  /** Output device and Bluetooth MIDI stay in Settings. */
  function openMidiSettings() {
    getDeps().openSettingsTab("midi");
  }

  return {
    moveMidiClip,
    openMidiRouteEditor,
    toggleMidiTrackEnabled,
    openMidiSettings,
    clipCallbacks,
    openMidiClipMenu,
    createMidiClipAt,
    editMidiClip,
    midiClipContextMenu,
    midiLaneContextMenu,
    midiTrackContextMenu,
  };
}
