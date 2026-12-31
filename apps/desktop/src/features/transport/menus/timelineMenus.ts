import type { MouseEvent as ReactMouseEvent } from "react";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import {
  getEffectiveBpmAt,
  type AppSettings,
  type AutomationJumpTargetSummary,
  type ClipSummary,
  type MarkerKind,
  type MidiClipSummary,
  type SectionMarkerSummary,
  type SongRegionSummary,
  type SongView,
  type TempoMarkerSummary,
  type TimeSignatureMarkerSummary,
  type TrackKind,
  type TrackSummary,
  type TransportSnapshot,
} from "@libretracks/shared/models";
import {
  confirmDialog,
  alertDialog,
  promptDialog,
} from "../../../shared/dialog/dialogService";
import { clientToZoomedCoords } from "../../../shared/uiZoom";
import { songSettingsSubmenus } from "../songs/songSubmenus";
import { lyricsSongMenuItems } from "../../lyrics/lyricsSongMenu";
import { medleyMenuItems } from "../medley/medleyMenus";
import { chartSourceSongMenuItems } from "../../chartSources/chartSourceSongMenu";
import { chartEditSongMenuItems } from "../charts/chartEditSongMenu";
import { createAutomationMenus } from "./automationMenus";
import { createTempoLaneMenus } from "./tempoLaneMenus";
import { songStepReorderIndex } from "../timeline/songDropReorder";
import {
  parseBpmDraft,
  parseTimeSignatureDraft,
} from "../tempo/tempoFieldInput";
import {
  createSectionMarker,
  createSongRegion,
  deleteSectionMarker,
  deleteSongRegion,
  deleteSongTempoMarker,
  deleteSongTimeSignatureMarker,
  deleteTrack,
  deleteTracks,
  isMobileApp,
  moveTrack,
  reorderSongRegion,
  scheduleMarkerJump,
  setSectionMarkerColor,
  setSectionMarkerKind,
  updateSectionMarker,
  updateSongRegion,
  updateSongRegionKey,
  updateSongRegionWarp,
  updateSongTimeSignature,
  updateTrack,
  upsertSongTempoMarker,
  setSongClickTempoAt,
  upsertSongTimeSignatureMarker,
  SONG_KEY_OPTIONS,
} from "../desktopApi";
import {
  availableCueKinds,
  availableSectionKinds,
  markerColor,
  markerKindCategory,
  markerKindColor,
  markerKindLabel,
  markerKindVariants,
} from "../markerKinds";
import { AUTOMATION_TRACK_ID, PITCH_TRACK_ID, TEMPO_TRACK_ID } from "../library/pendingAudioImports";
import { useTimelineUIStore } from "../uiStore";
import { useReferenceExportStore } from "../reference/referenceExportStore";
import { referenceBlockedNow } from "../reference/useReferenceMode";
import {
  findPreviousFolderTrack,
  findTrack,
  formatBpmDraft,
  formatClock,
} from "../helpers";
import {
  TIMELINE_COLOR_PRESETS,
  normalizeTimelineColorInput,
  resolveSharedTimelineColor,
} from "../colors/timelineColors";
import type {
  ContextMenuAction,
  ContextMenuState,
  TimelineRangeSelection,
  SettingsTab,
} from "../types";
import type { AutomationCueDraft } from "../panels/AutomationCueModal";
import type { MidiClipDraft } from "../panels/MidiClipModal";
import { createMidiMenus } from "./midiMenus";
import { createMarkerKindMenus } from "./markerKindMenus";
import { createTrackFolderMenus } from "./trackFolderMenus";
import { createChannelModeMenu } from "./channelModeMenu";
import { colorPickerActions } from "./colorPickerMenu";
import { clipContextMenuActions } from "./clipMenu";
import { menuSection, submenuAction } from "./menuSections";
import type { ExportSongTarget } from "../panels/ExportSongModal";
import { openRenderSong } from "../render/renderStore";
import { isGuestMirrorMode } from "../desktopApi";
import { openSongAnalysis } from "../songAnalysis/songAnalysisStore";
import { songCuesMenuItems } from "../cues/songCuesMenu";
import { openSongInfo } from "../songInfo/songInfoStore";
import { openStructureEditor } from "../structure/structureEditor";
import { tempoRampAction } from "../tempo/tempoRampAction";
import { createKeyChangeCallbacks, keyChangeAtCursorAction } from "../keyChanges/keyChangeMenus";
import type { ShortcutActionId } from "../keyboard/actions";
import { createVideoMenus } from "./videoMenus";
import { matchAliasesAction } from "../templates/matchAliases";
import { songCoverMenuItems } from "../songs/songCoverMenu";
import { commitTrackEqChange, commitTrackEqsChange } from "../desktopApi";
import { setSong } from "../songStore";
import { commitTrackEqs, trackTakesEq } from "../tracks/trackEqHandlers";

type Translate = (key: string, options?: Record<string, unknown>) => string;

export type ColorPickerPopoverState = {
  x: number;
  y: number;
  title: string;
  initialColor: string;
  onApply: (color: string) => Promise<void>;
};

export function createAutomationCueId() {
  return `automation_${Date.now().toString(36)}_${Math.random()
    .toString(36)
    .slice(2, 8)}`;
}

export function automationTargetLabel(
  currentSong: SongView,
  target: AutomationJumpTargetSummary,
  t: Translate,
) {
  if (target.kind === "region") {
    return (
      currentSong.regions.find((region) => region.id === target.regionId)
        ?.name ?? t("transport.automation.defaultRegionTarget")
    );
  }

  if (target.kind === "marker") {
    return (
      currentSong.sectionMarkers.find(
        (marker) => marker.id === target.markerId,
      )?.name ?? t("transport.automation.defaultMarkerTarget")
    );
  }

  return formatClock(target.seconds);
}

/**
 * Dependencies for the timeline context-menu builders extracted from
 * TransportPanelContent. The factory is instantiated once (useMemo with [])
 * and reads a fresh deps snapshot through `getDeps` on every invocation, so
 * the returned functions are referentially stable while never seeing stale
 * state — the same ref-mirror pattern as the other create*Handlers slices.
 */
export type TimelineMenuDeps = {
  t: Translate;
  shortcutHint: (actionId: ShortcutActionId) => string;
  song: SongView | null;
  songBaseBpm: number;
  displayedTimeSignature: string;
  appSettings: AppSettings;
  selectedClipIds: string[];
  selectedClipSummaries: ClipSummary[];
  songRef: { current: SongView | null };
  displayPositionSecondsRef: { current: number };
  contextMenuPositionRef: { current: { x: number; y: number } };
  optimisticallyAppliedRevisionsRef: { current: Set<number> };
  tempoDraftDirtyRef: { current: boolean };
  runAction: (
    work: () => Promise<void>,
    options?: { busy?: boolean },
  ) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  refreshSongView: (options?: {
    sync?: boolean;
  }) => Promise<unknown>;
  setStatus: (message: string) => void;
  setContextMenu: (next: ContextMenuState) => void;
  setColorPickerPopover: (next: ColorPickerPopoverState | null) => void;
  setTempoDraft: (next: string) => void;
  setTimeSignatureDraft: (next: string) => void;
  setSelectedRegionId: (next: string | null) => void;
  setSelectedTimelineRange: (next: TimelineRangeSelection | null) => void;
  setSelectedClipId: (next: string | null) => void;
  setSelectedSectionId: (next: string | null) => void;
  setExportSongTarget: (next: ExportSongTarget | null) => void;
  setAutomationCueDraft: (next: AutomationCueDraft | null) => void;
  setMidiClipDraft: (next: MidiClipDraft | null) => void;
  openMidiRouteEditor: (trackId: string) => void;
  toggleMidiTrackEnabled: (trackId: string) => void;
  deleteMidiClip: (clipId: string) => Promise<unknown>;
  moveMidiClip: (clipId: string, timelineStartSeconds: number, targetTrackId?: string | null) => void;
  /** Opens Settings on a tab (Setlist's «MIDI settings…»). */
  openSettingsTab: (tab: SettingsTab) => void;
  /** Video clip edits (absent on mobile, where video is read-only). */
  videoHandlers?: import("../video/videoClipHandlers").VideoClipHandlers;
  /** Extra clip-menu entries other video steps add (e.g. extract audio). */
  videoExtraClipActions?: (
    clip: import("@libretracks/shared/models").VideoClipSummary,
  ) => ContextMenuAction[];
  setIsMixSceneModalOpen: (next: boolean) => void;
  clearSelection: () => void;
  selectTrack: (trackIds: string[]) => void;
  recordRecentColor: (color: string | null) => void;
  splitSongRegionAtCursor: (
    regionId: string,
    regionStart: number,
    regionEnd: number,
  ) => Promise<unknown>;
  duplicateClipGroup: (
    sourceClips: ClipSummary[],
    targetStartSeconds?: number,
  ) => Promise<unknown>;
  syncSongLibraryFolderAfterRename: (
    oldSongName: string,
    newSongName: string,
  ) => Promise<unknown>;
  clearLibraryDragPreview: () => void;
  handleCreateTrack: (
    kind: TrackKind,
    anchorTrack: TrackSummary | null,
    parentTrackId?: string | null,
  ) => Promise<void>;
  /** Devuelve la fila al alto global. */
  resetTrackRowHeight: (trackId: string) => void;
  handleSetTrackColor: (
    track: TrackSummary,
    color: string | null,
  ) => Promise<unknown>;
  handleSetTrackColors: (
    tracks: TrackSummary[],
    color: string | null,
  ) => Promise<unknown>;
  handleSetClipColors: (
    clips: ClipSummary[],
    color: string | null,
  ) => Promise<unknown>;
  /** Color por grupo (guía, batería, guitarras…); `[]` = todas. Devuelve si
   * alguna pista cambió. */
  handleColorTracksByGroup: (trackIds: string[]) => Promise<boolean>;
  /** Reordena por grupo; devuelve si el orden cambió. */
  handleSortTracksByGroup: () => Promise<boolean>;
  audioRoutingOptions: Array<{ value: string; label: string }>;
};

export function createTimelineMenus(getDeps: () => TimelineMenuDeps) {
  /** «Colorear por grupo»: el backend reconoce cada pista por su nombre. */
  function colorByGroupAction(label: string, trackIds: string[]): ContextMenuAction {
    const d = getDeps();
    return {
      label,
      onSelect: async () => {
        const changed = await d.handleColorTracksByGroup(trackIds);
        d.setStatus(
          d.t(
            changed
              ? "transport.status.tracksColoredByGroup"
              : "transport.status.noTrackGroupRecognized",
          ),
        );
      },
    };
  }

  function openMenu(
    event: ReactMouseEvent,
    title: string,
    actions: ContextMenuAction[],
  ) {
    const d = getDeps();
    event.preventDefault();
    event.stopPropagation();
    const { x, y } = clientToZoomedCoords(event.clientX, event.clientY);
    d.contextMenuPositionRef.current = { x, y };
    d.setColorPickerPopover(null);
    d.setContextMenu({
      x,
      y,
      title,
      actions,
    });
  }

  function bumpContextMenuPosition() {
    const d = getDeps();
    const position = d.contextMenuPositionRef.current;
    const next = { x: position.x + 12, y: position.y + 12 };
    d.contextMenuPositionRef.current = next;
    return next;
  }

  /** Entry that opens `actions` as a submenu (same reopen pattern as fades). */
  function songSubmenu(title: string, actions: ContextMenuAction[]): ContextMenuAction {
    return submenuAction(title, actions, () => {
      const next = bumpContextMenuPosition();
      getDeps().setContextMenu({ x: next.x, y: next.y, title, actions });
    });
  }

  function openCustomColorPopover(
    title: string,
    initialColor: string | null | undefined,
    onColor: (color: string) => Promise<void>,
  ) {
    const d = getDeps();
    const position = d.contextMenuPositionRef.current;
    d.setColorPickerPopover({
      x: position.x + 12,
      y: position.y + 12,
      title,
      initialColor: normalizeTimelineColorInput(initialColor) ?? "#3CDDC7",
      onApply: onColor,
    });
  }

  /** Open a nested menu offset from the current one, the way the colour
   * picker already does. The multi-selection mix entries need it: there is no
   * submenu support in ContextMenuAction, and a phone has no fader to drag. */
  function openSubMenu(title: string, actions: ContextMenuAction[]) {
    const d = getDeps();
    const position = d.contextMenuPositionRef.current;
    const nextPosition = { x: position.x + 12, y: position.y + 12 };
    d.contextMenuPositionRef.current = nextPosition;
    d.setContextMenu({
      x: nextPosition.x,
      y: nextPosition.y,
      title,
      actions,
    });
  }

  function openColorMenu(
    title: string,
    currentColor: string | null | undefined,
    onColor: (color: string | null) => Promise<void>,
  ) {
    const d = getDeps();
    openSubMenu(
      title,
      colorPickerActions({
        title,
        currentColor,
        onColor,
        recordRecentColor: d.recordRecentColor,
        openCustomColorPopover,
      }),
    );
  }

  function rulerContextMenu(
    positionSeconds: number,
    timelineRange: TimelineRangeSelection | null,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t, song } = d;
    const createMarkerAction: ContextMenuAction = timelineRange
      ? {
          label: t("transport.menu.createSongRegionFromSelection"),
          onSelect: async () => {
            await d.runAction(async () => {
              const nextSnapshot = await createSongRegion(
                timelineRange.startSeconds,
                timelineRange.endSeconds,
              );
              d.applyPlaybackSnapshot(nextSnapshot);
              d.clearSelection();
              d.setSelectedRegionId(null);
              d.setSelectedTimelineRange(null);
              d.setStatus(
                t("transport.status.songCreatedInRange", {
                  start: formatClock(timelineRange.startSeconds),
                  end: formatClock(timelineRange.endSeconds),
                }),
              );
            });
          },
        }
      : {
          // Creating a marker opens a Section / Cue / Custom chooser so the
          // marker is born already typed and named — a cue lands in the cue
          // lane instead of stacking on a section at the same position.
          label: t("transport.menu.createMarker"),
          onSelect: () => openCreateMarkerKindMenu(positionSeconds),
        };

    return [
      ...menuSection(t("transport.menu.groups.create"), [
        createMarkerAction,
        {
          label: t("transport.automation.createCue"),
          // Only a loaded song is required: a cue whose job is a pad change, a
          // mute or a jump to an exact position needs neither regions nor
          // markers (the editor falls back to a frame target).
          disabled: !song,
          onSelect: () => createAutomationCueAt(positionSeconds),
        },
      ]),
      ...menuSection(t("transport.menu.groups.tempoMeter"), [
        ...tempoLaneMenus.rulerTempoItems(positionSeconds, getEffectiveBpmAt(song, positionSeconds)),
        {
          label: t("transport.menu.createTimeSignatureMarker"),
          disabled: !song,
          onSelect: () => createTimeSignatureMarkerAt(positionSeconds),
        },
      ]),
      {
        label: t("transport.menu.clearTimelineSelection"),
        disabled: !timelineRange,
        onSelect: () => {
          d.setSelectedTimelineRange(null);
          d.setStatus(t("transport.status.timelineSelectionCleared"));
        },
      },
    ];
  }

  // Crear/cambiar tempo y compas, fuera del menu de la regla: la barra tactil
  // los ofrece tambien, y en un movil el clic derecho no es una puerta.
  async function changeTimelineBpmAt(positionSeconds: number) {
    const d = getDeps();
    const { t } = d;
    const nextBpm = parseBpmDraft(
      (await promptDialog(
        t("transport.prompt.timelineBpm"),
        d.songBaseBpm.toFixed(2),
      )) ?? "",
    );
    if (nextBpm === null) {
      return;
    }

    await d.runAction(async () => {
      // Solo el clic y la cuadrícula: nunca cambia la velocidad del audio
      // (eso es «Cambiar la velocidad de la pista desde aquí»).
      const nextSnapshot = await setSongClickTempoAt(positionSeconds, nextBpm);
      d.optimisticallyAppliedRevisionsRef.current.add(
        nextSnapshot.projectRevision,
      );
      await d.refreshSongView({ sync: true });
      d.applyPlaybackSnapshot(nextSnapshot);
      d.tempoDraftDirtyRef.current = false;
      d.setTempoDraft(formatBpmDraft(nextBpm));
      d.setStatus(
        positionSeconds <= 0.0001
          ? t("transport.status.baseTimelineBpmUpdated", {
              bpm: nextBpm.toFixed(2),
            })
          : t("transport.status.tempoMarkerCreated", {
              time: formatClock(positionSeconds),
              bpm: nextBpm.toFixed(2),
            }),
      );
    });
  }

  async function createTimeSignatureMarkerAt(positionSeconds: number) {
    const d = getDeps();
    const nextSignature = parseTimeSignatureDraft(
      (await promptDialog(d.t("transport.menu.timeSignaturePrompt"), d.displayedTimeSignature)) ?? "",
    );
    if (!nextSignature) {
      return;
    }

    await d.runAction(async () => {
      const nextSnapshot =
        positionSeconds <= 0.0001
          ? await updateSongTimeSignature(nextSignature)
          : await upsertSongTimeSignatureMarker(
              positionSeconds,
              nextSignature,
            );
      d.applyPlaybackSnapshot(nextSnapshot);
      d.setTimeSignatureDraft(nextSignature);
      d.setStatus(
        d.t("transport.status.timeSignatureMarkerCreated", {
          signature: nextSignature,
          time: formatClock(positionSeconds),
        }),
      );
    });
  }

  // Split a specific song region at the current playhead. Shared by the song
  function songRegionContextMenu(
    region: SongRegionSummary,
    positionSeconds?: number,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const cursorSeconds = positionSeconds ?? d.displayPositionSecondsRef.current;
    // Splitting needs the playhead strictly inside this song.
    const canSplitSong =
      cursorSeconds > region.startSeconds && cursorSeconds < region.endSeconds;
    // Grouped by what the user is after; the delete stays last, alone.
    return [
      ...menuSection(t("transport.menu.groups.song"), [
        {
          label: t("transport.menu.renameSong"),
          shortcut: d.shortcutHint("edit.rename"),
          onSelect: async () => {
            const nextName = (
              await promptDialog(t("transport.prompt.songRename"), region.name)
            )?.trim();
            if (!nextName) {
              return;
            }

            await d.runAction(async () => {
              const nextSnapshot = await updateSongRegion(
                region.id,
                nextName,
                region.startSeconds,
                region.endSeconds,
              );
              d.applyPlaybackSnapshot(nextSnapshot);
              await d.syncSongLibraryFolderAfterRename(region.name, nextName);
              d.setStatus(t("transport.status.songRenamed", { name: nextName }));
            });
          },
        },
        ...songCoverMenuItems(region, t, d),
        ...([-1, 1] as const).map((step) => {
          const regions = (d.songRef.current ?? d.song)?.regions ?? [];
          const targetIndex = songStepReorderIndex(regions, region.id, step);
          return {
            label: t(step < 0 ? "transport.menu.moveSongEarlier" : "transport.menu.moveSongLater"),
            disabled: targetIndex === null,
            onSelect: () => {
              if (targetIndex === null) return;
              void d.runAction(async () => {
                d.applyPlaybackSnapshot(await reorderSongRegion(region.id, targetIndex));
              });
            },
          };
        }),
      ]),
      ...menuSection(t("transport.menu.groups.keyTempo"), [
        submenuAction(
          t("transport.menu.songKey", { defaultValue: "Nota de la canción" }),
          songRegionKeyActions(region),
          () => openSongRegionKeyMenu(region),
        ),
        keyChangeAtCursorAction(region, cursorSeconds, d),
        {
          label: t("transport.menu.changeRegionWarpSourceBpm"),
          onSelect: async () => {
            const currentSourceBpm =
              region.warpSourceBpm ??
              getEffectiveBpmAt(d.song, region.startSeconds);
            const input = (
              await promptDialog(
                t("transport.prompt.regionWarpSourceBpm"),
                currentSourceBpm.toFixed(2),
              )
            )?.trim();
            if (!input) {
              return;
            }
            const nextSourceBpm = Number(input.replace(",", "."));
            if (!Number.isFinite(nextSourceBpm) || nextSourceBpm <= 0) {
              return;
            }
            await d.runAction(async () => {
              const nextSnapshot = await updateSongRegionWarp(
                region.id,
                region.warpEnabled,
                nextSourceBpm,
              );
              await d.refreshSongView({ sync: true });
              d.applyPlaybackSnapshot(nextSnapshot);
              d.setStatus(
                t("transport.status.regionWarpSourceBpmUpdated", {
                  bpm: nextSourceBpm.toFixed(2),
                  name: region.name,
                }),
              );
            });
          },
        },
      ]),
      ...menuSection(t("transport.menu.groups.structure"), [
        {
          label: t("transport.structure.menuItem"),
          onSelect: () => openStructureEditor(region.id),
        },
        ...medleyMenuItems(region, (d.songRef.current ?? d.song)?.regions ?? [], t),
        songSubmenu(
          t("transport.menu.groups.lyricsCharts", { defaultValue: "Letra y acordes" }),
          [
            ...chartEditSongMenuItems(region, t, d.applyPlaybackSnapshot),
            ...lyricsSongMenuItems(region, t),
            ...chartSourceSongMenuItems(region, t),
          ],
        ),
        {
          label: t("transport.menu.splitSongAtCursor", {
            defaultValue: "Partir canción en el cursor",
          }),
          shortcut: d.shortcutHint("edit.splitSong"),
          disabled: !canSplitSong,
          onSelect: async () => {
            await d.splitSongRegionAtCursor(
              region.id,
              region.startSeconds,
              region.endSeconds,
            );
          },
        },
      ]),
      ...menuSection(
        t("transport.menu.groups.playback"),
        songSettingsSubmenus(region, {
          ...d,
          globalCountStyle: d.appSettings.voiceGuideCountStyle,
          nextPosition: bumpContextMenuPosition,
          regions: (d.songRef.current ?? d.song)?.regions,
          song: d.songRef.current ?? d.song,
          defaultCrossfadeSeconds: d.appSettings.defaultCrossfadeSeconds,
        }),
      ),
      ...menuSection(t("transport.menu.groups.export"), [
        songSubmenu(t("transport.menu.groups.exportSubmenu", { defaultValue: "Exportar" }), [
        {
          label: t("transport.menu.exportSong", {
            defaultValue: "Exportar Cancion",
          }),
          disabled: isGuestMirrorMode() || referenceBlockedNow("export_region_as_package"),
          onSelect: () => {
            d.setExportSongTarget({
              regionId: region.id,
              regionName: region.name,
            });
          },
        },
        ...(isMobileApp
          ? []
          : [
              {
                label: t("reference.menuEntry"),
                disabled: isGuestMirrorMode() || referenceBlockedNow("export_reference_package"),
                onSelect: () =>
                  useReferenceExportStore
                    .getState()
                    .open({ kind: "song", regionId: region.id, regionName: region.name }),
              },
            ]),
        {
          label: t("transport.menu.renderSong"),
          disabled: isGuestMirrorMode() || referenceBlockedNow("render_song_audio"),
          onSelect: () => {
            openRenderSong({ regionId: region.id, regionName: region.name });
          },
        },
        ]),
        ...(FEATURE_FLAGS.songAnalysis
          ? [
              {
                label: t("transport.menu.analyzeSong"),
                disabled: isGuestMirrorMode(),
                onSelect: () => {
                  openSongAnalysis({ regionId: region.id, regionName: region.name });
                },
              },
            ]
          : []),
        { label: t("transport.songInfo.menu"), onSelect: () => openSongInfo(region.id) },
        songSubmenu(t("transport.menu.groups.cues", { defaultValue: "Cues" }), songCuesMenuItems(region, t)),
      ]),
      {
        label: t("transport.menu.deleteSong"),
        shortcut: d.shortcutHint("edit.delete"),
        onSelect: async () => {
          await d.runAction(async () => {
            const nextSnapshot = await deleteSongRegion(region.id);
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setSelectedRegionId(null);
            d.setStatus(
              t("transport.status.songDeleted", { name: region.name }),
            );
          });
        },
      },
    ];
  }

  // Applies a new original key to a region (song) and refreshes the snapshot so
  // the timeline/remote badges recompute from region.key + transpose.
  async function setSongRegionKey(
    region: SongRegionSummary,
    key: string | null,
  ) {
    const d = getDeps();
    const { t } = d;
    await d.runAction(async () => {
      const nextSnapshot = await updateSongRegionKey(region.id, key);
      d.applyPlaybackSnapshot(nextSnapshot);
      d.setStatus(
        key
          ? t("transport.status.songKeyUpdated", {
              defaultValue: `Nota de «{{name}}» → {{key}}`,
              name: region.name,
              key,
            })
          : t("transport.status.songKeyCleared", {
              defaultValue: `Nota de «{{name}}» eliminada`,
              name: region.name,
            }),
      );
    });
  }

  // Submenu listing the 24 keys (plus "no key") for the region's original key.
  // The region's current key is marked with a swatch dot so it reads as
  // selected, mirroring the marker-kind picker's reopen-the-menu pattern.
  function songRegionKeyActions(region: SongRegionSummary): ContextMenuAction[] {
    const d = getDeps();
    const currentKey = region.key ?? null;
    return [
      {
        label: d.t("transport.menu.songKeyNone", { defaultValue: "Sin nota" }),
        swatch: currentKey === null ? "var(--lt-accent)" : undefined,
        onSelect: () => setSongRegionKey(region, null),
      },
      ...SONG_KEY_OPTIONS.map((key) => ({
        label: key,
        swatch: currentKey === key ? "var(--lt-accent)" : undefined,
        onSelect: () => setSongRegionKey(region, key),
      })),
    ];
  }

  function openSongRegionKeyMenu(region: SongRegionSummary) {
    const d = getDeps();
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title: d.t("transport.menu.songKey", {
        defaultValue: "Nota de la canción",
      }),
      actions: songRegionKeyActions(region),
    });
  }

  function tempoMarkerContextMenu(
    marker: TempoMarkerSummary,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    return [
      {
        label: t("transport.menu.changeBpm"),
        onSelect: async () => {
          const nextBpm = parseBpmDraft(
            (await promptDialog(
              t("transport.prompt.tempoMarkerBpm"),
              marker.bpm.toFixed(2),
            )) ?? "",
          );
          if (nextBpm === null) {
            return;
          }

          await d.runAction(async () => {
            const nextSnapshot = await upsertSongTempoMarker(
              marker.startSeconds,
              nextBpm,
            );
            d.optimisticallyAppliedRevisionsRef.current.add(
              nextSnapshot.projectRevision,
            );
            await d.refreshSongView({ sync: true });
            d.applyPlaybackSnapshot(nextSnapshot);
            d.tempoDraftDirtyRef.current = false;
            d.setTempoDraft(formatBpmDraft(nextBpm));
            d.setStatus(
              t("transport.status.tempoMarkerUpdated", {
                bpm: nextBpm.toFixed(2),
              }),
            );
          });
        },
      },
      tempoRampAction(marker, { ...d, song: d.songRef.current }),
      {
        label: t("transport.menu.deleteMarker"),
        onSelect: async () => {
          await d.runAction(async () => {
            const nextSnapshot = await deleteSongTempoMarker(marker.id);
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setStatus(
              t("transport.status.tempoMarkerDeleted", {
                time: formatClock(marker.startSeconds),
              }),
            );
          });
        },
      },
    ];
  }

  function timeSignatureMarkerContextMenu(
    marker: TimeSignatureMarkerSummary,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    return [
      {
        label: t("transport.menu.changeTimeSignature"),
        onSelect: async () => {
          const nextSignature = parseTimeSignatureDraft(
            (await promptDialog(d.t("transport.menu.timeSignaturePrompt"), marker.signature)) ?? "",
          );
          if (!nextSignature) {
            return;
          }

          await d.runAction(async () => {
            const nextSnapshot = await upsertSongTimeSignatureMarker(
              marker.startSeconds,
              nextSignature,
            );
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setTimeSignatureDraft(nextSignature);
            d.setStatus(d.t("transport.status.timeSignatureUpdated", { signature: nextSignature }));
          });
        },
      },
      {
        label: t("transport.menu.deleteMarker"),
        onSelect: async () => {
          await d.runAction(async () => {
            const nextSnapshot = await deleteSongTimeSignatureMarker(marker.id);
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setStatus(
              d.t("transport.status.timeSignatureMarkerDeleted", { time: formatClock(marker.startSeconds) }),
            );
          });
        },
      },
    ];
  }

  const {
    createTypedMarker,
    openCreateMarkerKindMenu,
    openCreateSectionKindMenu,
    openCreateCueKindMenu,
    openMarkerKindMenu,
  } = createMarkerKindMenus(getDeps, bumpContextMenuPosition);
  const { folderActions } = createTrackFolderMenus(
    getDeps,
    bumpContextMenuPosition,
  );
  const { channelModeEntry } = createChannelModeMenu(getDeps, openSubMenu);

  function sectionContextMenu(section: SectionMarkerSummary): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const canEditMarker = Boolean(section);

    return [
      ...tempoLaneMenus.sectionPitchActions(section),
      ...menuSection(t("transport.menu.groups.navigate"), [
        {
          label: t("transport.menu.jumpToMarker"),
          disabled: !canEditMarker,
          onSelect: async () => {
            await d.runAction(async () => {
              const nextSnapshot = await scheduleMarkerJump(section.id);
              d.applyPlaybackSnapshot(nextSnapshot);
              d.setStatus(
                t("transport.status.markerCursorSent", { name: section.name }),
              );
            });
          },
        },
        ...autoVampActions(section),
      ]),
      ...menuSection(t("transport.menu.groups.edit"), [
        {
          label: t("common.rename"),
          shortcut: d.shortcutHint("edit.rename"),
          disabled: !canEditMarker,
          onSelect: async () => {
            const nextName = (
              await promptDialog(t("transport.prompt.markerRename"), section.name)
            )?.trim();
            if (!nextName) {
              return;
            }
            await d.runAction(async () => {
              const nextSnapshot = await updateSectionMarker(
                section.id,
                nextName,
                section.startSeconds,
              );
              d.applyPlaybackSnapshot(nextSnapshot);
              d.setStatus(
                t("transport.status.markerRenamed", { name: nextName }),
              );
            });
          },
        },
        {
          // Arrastrar la bandera es el gesto rapido; esto es el exacto. En movil
          // no hay alternativa: un pixel a poco zoom son varios compases.
          label: t("markerPosition.action", { defaultValue: "Posición…" }),
          disabled: !canEditMarker,
          onSelect: () =>
            useTimelineUIStore.getState().setMarkerPositionEditorId(section.id),
        },
        {
          label: t("transport.menu.markerKind"),
          swatch: markerColor(section),
          disabled: !canEditMarker,
          onSelect: () => openMarkerKindMenu(section),
        },
        // Colour is only user-editable for Custom markers — typed sections/cues
        // take their colour from the kind palette.
        ...(markerKindCategory(section.kind) === "section" &&
        (section.kind ?? "custom") === "custom"
          ? [
              {
                label: t("transport.menu.markerColor"),
                swatch: markerColor(section),
                disabled: !canEditMarker,
                onSelect: () =>
                  openColorMenu(
                    t("transport.menu.markerColor"),
                    section.color,
                    (color) =>
                      d.runAction(async () => {
                        const nextSnapshot = await setSectionMarkerColor(
                          section.id,
                          color,
                        );
                        d.applyPlaybackSnapshot(nextSnapshot);
                      }),
                  ),
              },
            ]
          : []),
      ]),
      {
        label: t("common.delete"),
        disabled: !canEditMarker,
        onSelect: async () => {
          await d.runAction(async () => {
            const nextSnapshot = await deleteSectionMarker(section.id);
            d.applyPlaybackSnapshot(nextSnapshot);
            d.setSelectedSectionId(null);
            d.setStatus(
              t("transport.status.markerDeleted", { name: section.name }),
            );
          });
        },
      },
    ];
  }

  const {
    createAutomationCueAt,
    editAutomationCue,
    automationCueContextMenu,
    automationTrackContextMenu,
    handleAddAutomationTrack,
    moveAutomationCue,
    setAutomationTrackOn,
    openMixScenes,
    autoVampActions,
  } = createAutomationMenus(getDeps);
  const tempoLaneMenus = createTempoLaneMenus(getDeps, createTimeSignatureMarkerAt);
  const {
    moveMidiClip,
    openMidiRouteEditor,
    toggleMidiTrackEnabled,
    openMidiSettings,
    createMidiClipAt,
    editMidiClip,
    midiClipContextMenu,
    midiLaneContextMenu,
    openMidiClipMenu,
    clipCallbacks: midiClipCallbacks,
    midiTrackContextMenu,
  } = createMidiMenus(getDeps, openColorMenu);
  const { openVideoClipMenu, videoTrackContextMenu } = createVideoMenus(getDeps, openColorMenu);

  function trackContextMenu(
    track: TrackSummary,
    laneSeconds?: number,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const currentSong = d.songRef.current;
    if (!currentSong) {
      return [];
    }

    if (track.kind === "midi") {
      return laneSeconds === undefined
        ? midiTrackContextMenu(track)
        : midiLaneContextMenu(track.id, laneSeconds);
    }
    if (track.kind === "video") {
      return videoTrackContextMenu(track);
    }

    const previousFolder = findPreviousFolderTrack(currentSong, track.id);
    const parentTrack = findTrack(currentSong, track.parentTrackId ?? null);
    const parentOfParent = parentTrack?.parentTrackId ?? null;

    // Right-clicking a folder should create the new track *inside* it (as its
    // first child); right-clicking a regular track inserts a sibling after it.
    const isFolder = track.kind === "folder";
    const createAnchor = isFolder ? null : track;
    const createParentId = isFolder ? track.id : track.parentTrackId ?? null;

    const insertActions: ContextMenuAction[] = [
      {
        label: t("transport.menu.insertTrack"),
        onSelect: () =>
          d.handleCreateTrack("audio", createAnchor, createParentId),
      },
      {
        label: t("transport.menu.insertFolderTrack"),
        onSelect: () =>
          d.handleCreateTrack("folder", createAnchor, createParentId),
      },
      {
        label: t("transport.midi.addTrack"),
        onSelect: () => d.handleCreateTrack("midi", createAnchor, createParentId),
      },
      // Offer the automation lane here too, anchored after this track, so the
      // user can add it from a track's own menu (not only the empty area).
      ...(currentSong.automationTrack
        ? []
        : [
            {
              label: t("transport.automation.addTrack"),
              onSelect: () => handleAddAutomationTrack(track.id),
            },
          ]),
      ...tempoLaneMenus.addLaneTrackItems(),
    ];

    // The track itself, then what to add next to it, then folders; the delete
    // stays last, alone.
    return [
      ...menuSection(t("transport.menu.groups.track"), [
        {
          label: t("common.rename"),
          shortcut: d.shortcutHint("edit.rename"),
          onSelect: async () => {
            const nextName = (
              await promptDialog(t("transport.prompt.trackRename"), track.name)
            )?.trim();
            if (!nextName) {
              return;
            }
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
        ...(track.kind === "folder"
          ? []
          : [colorByGroupAction(t("transport.menu.colorByGroup"), [track.id])]),
        // Las palabras con las que una plantilla manda stems aquí al soltarlos.
        ...(FEATURE_FLAGS.songTemplates ? [matchAliasesAction(track, d)] : []),
        // Modo de canal (estereo, mono, solo L, solo R): solo pistas de
        // audio (una carpeta no tiene canales propios). No toca el fichero.
        ...(isFolder ? [] : [channelModeEntry(track)]),
        {
          // Alcanzable tambien sin puntero: en movil la franja de 4 px del
          // borde de la fila -y con ella su doble clic- no existe, porque se
          // comia los scrolls.
          label: t("trackHeader.resetRowHeight", {
            defaultValue: "Restablecer alto de la pista",
          }),
          onSelect: () => d.resetTrackRowHeight(track.id),
        },
      ]),
      ...menuSection(t("transport.menu.groups.insert"), insertActions),
      ...menuSection(t("transport.menu.groups.folder"), [
        {
          label: t("transport.menu.indentIntoPreviousFolder"),
          disabled: !previousFolder,
          onSelect: async () => {
            if (!previousFolder) {
              return;
            }
            await d.runAction(async () => {
              const nextSnapshot = await moveTrack({
                trackId: track.id,
                parentTrackId: previousFolder.id,
              });
              d.applyPlaybackSnapshot(nextSnapshot);
              await d.refreshSongView();
              d.setStatus(
                t("transport.status.trackMovedIntoFolder", {
                  name: previousFolder.name,
                }),
              );
            });
          },
        },
        {
          label: t("transport.menu.removeFromFolder"),
          disabled: !track.parentTrackId,
          onSelect: async () => {
            await d.runAction(async () => {
              const nextSnapshot = await moveTrack({
                trackId: track.id,
                insertAfterTrackId: track.parentTrackId ?? null,
                parentTrackId: parentOfParent,
              });
              d.applyPlaybackSnapshot(nextSnapshot);
              await d.refreshSongView();
              d.setStatus(
                t("transport.status.trackRemovedFromFolder", {
                  name: track.name,
                }),
              );
            });
          },
        },
      ]),
      {
        label: t("common.delete"),
        onSelect: async () => {
          const clipCount = currentSong.clips.filter(
            (clip) => clip.trackId === track.id,
          ).length;
          if (
            track.kind === "audio" &&
            clipCount > 0 &&
            !(await confirmDialog(t("transport.confirm.deleteTrackWithClips")))
          ) {
            return;
          }

          await d.runAction(async () => {
            const nextSnapshot = await deleteTrack(track.id);
            d.optimisticallyAppliedRevisionsRef.current.add(
              nextSnapshot.projectRevision,
            );
            d.applyPlaybackSnapshot(nextSnapshot);
            d.clearLibraryDragPreview();
            // Deleting a track removes its clips but the surviving clips
            // still reference the same waveformKeys, and orphaned cache
            // entries are harmless until the next full reload. Skip the
            // ~27 MB waveform payload to keep the UI responsive.
            await d.refreshSongView();
            d.setStatus(
              t("transport.status.trackDeleted", { name: track.name }),
            );
          });
        },
      },
    ];
  }

  function multiTrackContextMenu(
    tracks: TrackSummary[],
    sourceTrack: TrackSummary | null = null,
  ): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const currentColor = resolveSharedTimelineColor(tracks);
    // Copiar el EQ de la pista del clic derecho a las demás seleccionadas
    // (plan track-eq-2, paso 02): una llamada y un paso de deshacer.
    const eqTargets = sourceTrack && trackTakesEq(sourceTrack)
      ? tracks.filter((track) => track.id !== sourceTrack.id && trackTakesEq(track))
      : [];
    const eqActions: ContextMenuAction[] =
      sourceTrack && eqTargets.length > 0
        ? [
            {
              label: t("eq.copyToSelected", { name: sourceTrack.name }),
              onSelect: () =>
                commitTrackEqs(
                  {
                    runAction: d.runAction,
                    setSong,
                    applyPlaybackSnapshot: d.applyPlaybackSnapshot,
                    optimisticallyAppliedRevisionsRef: d.optimisticallyAppliedRevisionsRef,
                    commitTrackEqChange,
                    commitTrackEqsChange,
                  },
                  eqTargets.map((track) => track.id),
                  findTrack(d.songRef.current, sourceTrack.id)?.eq ?? sourceTrack.eq ?? null,
                ),
            },
          ]
        : [];
    return [
      ...menuSection(t("transport.menu.groups.track"), [
        {
          label: t("transport.menu.selectColor"),
          swatch: currentColor ?? undefined,
          onSelect: () =>
            openColorMenu(
              t("transport.menu.colorOfTracks", { count: tracks.length }),
              currentColor,
              (color) => d.handleSetTrackColors(tracks, color).then(() => undefined),
            ),
        },
        colorByGroupAction(
          t("transport.menu.colorByGroup"),
          tracks.map((track) => track.id),
        ),
        ...eqActions,
      ]),
      // Meter varias pistas en una carpeta de una vez. Arrastrando habia que
      // repetir el gesto una por una, y acertar el 40% central de la fila de
      // la carpeta con un dedo es una moneda al aire.
      ...menuSection(t("transport.menu.groups.folder"), folderActions(tracks)),
      {
        // Una sola llamada al backend: un sync del motor, un snapshot y una
        // entrada de historial, en vez de N idas y vueltas. Mismo camino que
        // ya usaba el atajo de teclado.
        label: t("common.delete"),
        shortcut: d.shortcutHint("edit.delete"),
        onSelect: async () => {
          await d.runAction(async () => {
            const nextSnapshot = await deleteTracks(
              tracks.map((track) => track.id),
            );
            d.applyPlaybackSnapshot(nextSnapshot);
            d.clearSelection();
            d.setStatus(
              t("transport.status.tracksDeleted", { count: tracks.length }),
            );
          });
        },
      },
    ];
  }

  function globalTrackListContextMenu(): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const actions: ContextMenuAction[] = [
      {
        label: t("transport.menu.addAudioTrack"),
        onSelect: () => d.handleCreateTrack("audio", null, null),
      },
      {
        label: t("transport.menu.addFolderTrack"),
        onSelect: () => d.handleCreateTrack("folder", null, null),
      },
      {
        // Unlike the automation lane there can be several MIDI tracks (one per
        // target device), so this is always offered.
        label: t("transport.midi.addTrack"),
        onSelect: () => d.handleCreateTrack("midi", null, null),
      },
      ...(d.videoHandlers
        ? [{ label: t("transport.video.addTrack"), onSelect: () => d.handleCreateTrack("video", null, null) }]
        : []),
      // Phone: the "+" menu also brings a video from the device (paso 09 §2).
      ...(d.videoHandlers && isMobileApp
        ? [
            {
              label: t("transport.video.addFromGallery"),
              onSelect: () =>
                d.videoHandlers?.addVideosFromDevice(
                  { seconds: d.displayPositionSecondsRef.current, trackId: null },
                  "gallery",
                ),
            },
            {
              label: t("transport.video.addFromFiles"),
              onSelect: () =>
                d.videoHandlers?.addVideosFromDevice(
                  { seconds: d.displayPositionSecondsRef.current, trackId: null },
                  "files",
                ),
            },
          ]
        : []),
    ];

    // Offer the automation lane only when it isn't already present. From the
    // empty area below the tracks, anchor it after the last real track.
    if (!d.songRef.current?.automationTrack) {
      const realTracks = d.songRef.current?.tracks ?? [];
      const lastTrackId = realTracks.at(-1)?.id ?? null;
      actions.push({
        label: t("transport.automation.addTrack"),
        onSelect: () => handleAddAutomationTrack(lastTrackId),
      });
    }
    actions.push(...tempoLaneMenus.addLaneTrackItems());

    if ((d.songRef.current?.tracks.length ?? 0) > 0) {
      actions.push(colorByGroupAction(t("transport.menu.colorAllByGroup"), []));
      actions.push({
        label: t("transport.menu.sortByGroup"),
        onSelect: async () => {
          const changed = await d.handleSortTracksByGroup();
          d.setStatus(
            t(
              changed
                ? "transport.status.tracksSortedByGroup"
                : "transport.status.tracksAlreadySortedByGroup",
            ),
          );
        },
      });
    }

    return actions;
  }

  function handleTrackHeaderContextMenu(
    event: ReactMouseEvent<HTMLDivElement>,
    trackId: string,
  ) {
    const d = getDeps();
    // The synthetic automation lane is not a real song track, so it has its
    // own reduced menu (create cue / remove track).
    if (trackId === AUTOMATION_TRACK_ID) {
      openMenu(
        event,
        d.t("transport.automation.menuTitle"),
        automationTrackContextMenu(),
      );
      return;
    }
    // Pistas de tempo y tono: no son pistas de la canción; su menú solo las quita.
    if (trackId === TEMPO_TRACK_ID || trackId === PITCH_TRACK_ID) {
      const isTempo = trackId === TEMPO_TRACK_ID;
      openMenu(event, d.t(isTempo ? "transport.tempoLane.trackName" : "transport.pitchLane.trackName"), [
        {
          label: d.t(isTempo ? "transport.tempoLane.hide" : "transport.pitchLane.hide"),
          onSelect: () => {
            const ui = useTimelineUIStore.getState();
            if (isTempo) ui.setTempoLaneVisible(false);
            else ui.setPitchLaneVisible(false);
          },
        },
        ...tempoLaneMenus.addLaneTrackItems(),
      ]);
      return;
    }

    const track = findTrack(d.songRef.current, trackId);
    if (!track) {
      return;
    }

    const currentSelection = useTimelineUIStore.getState().selectedTrackIds;
    const selectedTracks = currentSelection
      .map((selectedTrackId) => findTrack(d.songRef.current, selectedTrackId))
      .filter((candidate): candidate is TrackSummary => candidate !== null);

    if (currentSelection.includes(track.id) && selectedTracks.length > 1) {
      openMenu(
        event,
        `${selectedTracks.length} tracks`,
        multiTrackContextMenu(selectedTracks, track),
      );
      return;
    }

    d.selectTrack([track.id]);
    openMenu(event, track.name, trackContextMenu(track));
  }

  function clipContextMenu(clip: ClipSummary): ContextMenuAction[] {
    return clipContextMenuActions({
      clip,
      deps: getDeps(),
      openColorMenu,
      openSubMenu,
    });
  }

  return {
    openMenu,
    openColorMenu,
    createTypedMarker,
    openCreateMarkerKindMenu,
    openCreateSectionKindMenu,
    openCreateCueKindMenu,
    changeTimelineBpmAt,
    createTimeSignatureMarkerAt,
    createAutomationCueAt,
    editAutomationCue,
    automationCueContextMenu,
    createMidiClipAt,
    editMidiClip,
    midiClipContextMenu,
    midiLaneContextMenu,
    openMidiClipMenu,
    midiClipCallbacks,
    moveMidiClip,
    openMidiRouteEditor,
    toggleMidiTrackEnabled,
    openMidiSettings,
    keyChangeCallbacks: createKeyChangeCallbacks(getDeps),
    openVideoClipMenu,
    rulerContextMenu,
    songRegionContextMenu,
    tempoMarkerContextMenu,
    timeSignatureMarkerContextMenu,
    ...tempoLaneMenus,
    sectionContextMenu,
    automationTrackContextMenu,
    moveAutomationCue,
    setAutomationTrackOn,
    openMixScenes,
    trackContextMenu,
    multiTrackContextMenu,
    globalTrackListContextMenu,
    handleTrackHeaderContextMenu,
    handleAddAutomationTrack,
    clipContextMenu,
  };
}

export type TimelineMenus = ReturnType<typeof createTimelineMenus>;
