import {
  act as rtlAct,
  cleanup,
  fireEvent as rtlFireEvent,
  render as rtlRender,
  screen as rtlScreen,
  waitFor as rtlWaitFor,
  within as rtlWithin,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import i18n from "../shared/i18n";
import { LOCALES } from "../shared/i18n/resources";

const enMessages = LOCALES.en;
import { INITIAL_LANGUAGES_STATE, useLanguagesStore } from "../features/languages/languagesStore";
import { INITIAL_MCP_STATE, useMcpStore } from "../features/mcp/mcpStore";
import { useTransportStore as transportStore } from "../features/transport/store";
import { useSongStore } from "../features/transport/songStore";
import { useChartEditorStore } from "../features/transport/charts/chartEditorStore";
import { useGeneralFollowStore } from "../features/transport/charts/LyricsFollowMenu";
import { useChartStyleStore } from "../features/transport/charts/ChartStyleMenu";
import { DEFAULT_CHART_STYLE } from "@libretracks/shared/charts/chartStyle";
import {
  DEFAULT_VIEW_MODE,
  TIMELINE_DEFAULT_FOLLOW_PLAYHEAD_ENABLED,
  TIMELINE_DEFAULT_SNAP_ENABLED,
  TIMELINE_DEFAULT_TRACK_HEIGHT as defaultTrackHeight,
  TIMELINE_DEFAULT_ZOOM_LEVEL,
  useTimelineUIStore,
} from "../features/transport/uiStore";
import { App as AppComponent } from "../app/App";
import { useTourStore } from "../features/tutorial/tourStore";
import {
  INITIAL_NETWORK_SESSION_STATE,
  useNetworkSessionStore,
} from "../features/network/networkSessionStore";
import { useCloudStore } from "../features/transport/cloud/cloudStore";
import { INITIAL_CHART_SOURCE_STATE, useChartSourceStore } from "../features/chartSources/chartSourceStore";
import { useChartImportStore } from "../features/chartSources/chartImportStore";
import { usePlanImportStore } from "../features/chartSources/planImportStore";
import {
  INITIAL_GUIDE_TRACK_PROMPT_STATE,
  useGuideTrackPromptStore,
} from "../features/transport/voiceGuide/guideTrackPrompt";
import { resetPendingPitchStore } from "../features/transport/tempo/pendingPitchStore";
import {
  INITIAL_REDUNDANCY_STATE,
  useRedundancyStore,
} from "../features/redundancy/redundancyStore";
import { INITIAL_LYRICS_STATE, useLyricsStore } from "../features/lyrics/lyricsStore";
import { useLevelSongsStore } from "../features/transport/levelSongs/levelSongsStore";
import { resetCueLibraryStore } from "../features/transport/cues/cueLibraryStore";
import { resetCommunityStore } from "../features/transport/cues/community/communityStore";
import { resetApplyCuesStore } from "../features/transport/cues/applyCuesStore";
import { resetCueImportStore } from "../features/transport/cues/cueImportStore";
import { useCollectFilesStore } from "../features/transport/collectFiles/collectFilesStore";
import { useMixSceneEditorStore } from "../features/transport/panels/mixScenes/mixSceneEditorStore";
import { useClipVolumeStore } from "../features/transport/clipVolume/clipVolumeStore";
import { useTrackEqStore } from "../features/transport/eq/trackEqStore";
import { useRenderStore } from "../features/transport/render/renderStore";
import { useReferenceExportStore } from "../features/transport/reference/referenceExportStore";
import {
  useBatchSongAnalysisStore,
  useSongAnalysisStore,
} from "../features/transport/songAnalysis/songAnalysisStore";
import { INITIAL_VIDEO_STATE, useVideoStore } from "../features/transport/video/videoStore";
import {
  INITIAL_STRUCTURE_STATE,
  useStructureStore,
} from "../features/transport/structure/structureStore";
import { resetVideoCanvasState } from "../features/transport/video/videoCanvasState";
import { useTrackRowWindowStore } from "../features/transport/tracks/useTrackRowWindow";
import { useRhythmStore } from "../features/transport/rhythm/rhythmStore";
import {
  INITIAL_SETLIST_STATE,
  useSetlistStore,
} from "../features/transport/setlist/setlistStore";
import { useMidiBankStore } from "../features/transport/midi/midiBankStore";
import { INITIAL_METER_STATE, useMeterStore } from "../features/transport/meterStore";
import { useMixerFilterStore } from "../features/transport/mixerFilterStore";
import {
  INITIAL_PREPARATION_STATUS,
  usePreparationStatusStore,
} from "../features/transport/preparationStatusStore";
import { emitWaveformReadyForTest, resetTestDesktopApiMock, testDesktopApiMock } from "../app/testDesktopApiMock";

export type MockWebviewDragDropEvent =
  | {
      payload:
        | { type: "over"; paths?: string[]; position: { x: number; y: number } }
        | { type: "drop"; paths: string[]; position: { x: number; y: number } }
        | { type: "cancel" };
      type?: "wrong-top-level-type";
      paths?: string[];
      position?: { x: number; y: number };
    };

let nativeDragDropHandler: ((event: MockWebviewDragDropEvent) => void) | null = null;
let mockNativeWebviewPosition = { x: 0, y: 0 };
export function setMockNativeWebviewPosition(position: { x: number; y: number }) {
  mockNativeWebviewPosition = position;
}
export const act = rtlAct;
export const fireEvent = rtlFireEvent;
export const render = rtlRender;
export const screen = rtlScreen;
export const waitFor = rtlWaitFor;
export const within = rtlWithin;
export const en = enMessages;
export const App = AppComponent;
export const TIMELINE_DEFAULT_TRACK_HEIGHT = defaultTrackHeight;
export const useTransportStore = transportStore;
const originalPointerEvent = window.PointerEvent;

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    position: async () => mockNativeWebviewPosition,
    onDragDropEvent: async (handler: (event: MockWebviewDragDropEvent) => void) => {
      nativeDragDropHandler = handler;
      return () => {
        if (nativeDragDropHandler === handler) {
          nativeDragDropHandler = null;
        }
      };
    },
  }),
}));

vi.mock("../features/transport/desktopApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../features/transport/desktopApi")>();
  const { testDesktopApiMock } = await import("../app/testDesktopApiMock");

  return {
    ...actual,
    isTauriApp: true,
    listenToTransportLifecycle: vi.fn(testDesktopApiMock.listenToTransportLifecycle),
    listenToAudioMeters: vi.fn(testDesktopApiMock.listenToAudioMeters),
    listenToRegionMeters: vi.fn(testDesktopApiMock.listenToRegionMeters),
    listenToAudioDeviceStatus: vi.fn(testDesktopApiMock.listenToAudioDeviceStatus),
    listenToLibraryImportProgress: vi.fn(testDesktopApiMock.listenToLibraryImportProgress),
    listenToProjectLoadProgress: vi.fn(testDesktopApiMock.listenToProjectLoadProgress),
    listenToWaveformReady: vi.fn(testDesktopApiMock.listenToWaveformReady),
    listenToWaveformProgress: vi.fn(testDesktopApiMock.listenToWaveformProgress),
    listenToSettingsUpdated: vi.fn(testDesktopApiMock.listenToSettingsUpdated),
    listenToAudioIdleWake: vi.fn(testDesktopApiMock.listenToAudioIdleWake),
    takeAudioIdleWake: vi.fn(testDesktopApiMock.takeAudioIdleWake),
    listenToMidiRawMessage: vi.fn(testDesktopApiMock.listenToMidiRawMessage),
    // Loops de batería y one shots (plan drum-loops).
    listenToRhythmMeters: vi.fn(testDesktopApiMock.listenToRhythmMeters),
    getRhythmLibrary: vi.fn(testDesktopApiMock.getRhythmLibrary),
    getRhythmState: vi.fn(testDesktopApiMock.getRhythmState),
    saveLoopPattern: vi.fn(testDesktopApiMock.saveLoopPattern),
    deleteLoopPattern: vi.fn(testDesktopApiMock.deleteLoopPattern),
    saveDrumKit: vi.fn(testDesktopApiMock.saveDrumKit),
    deleteDrumKit: vi.fn(testDesktopApiMock.deleteDrumKit),
    saveOneShotSet: vi.fn(testDesktopApiMock.saveOneShotSet),
    assignLoopToSong: vi.fn(testDesktopApiMock.assignLoopToSong),
    clearSongLoop: vi.fn(testDesktopApiMock.clearSongLoop),
    loopToggle: vi.fn(testDesktopApiMock.loopToggle),
    setLoopPlaying: vi.fn(testDesktopApiMock.setLoopPlaying),
    loopToggleRow: vi.fn(testDesktopApiMock.loopToggleRow),
    loopSetRow: vi.fn(testDesktopApiMock.loopSetRow),
    loopSetAllRows: vi.fn(testDesktopApiMock.loopSetAllRows),
    oneShotDown: vi.fn(testDesktopApiMock.oneShotDown),
    oneShotUp: vi.fn(testDesktopApiMock.oneShotUp),
    oneShotsStopAll: vi.fn(testDesktopApiMock.oneShotsStopAll),
    setLoopConfig: vi.fn(testDesktopApiMock.setLoopConfig),
    setOneShotConfig: vi.fn(testDesktopApiMock.setOneShotConfig),
    setActivePattern: vi.fn(testDesktopApiMock.setActivePattern),
    setOneShotBank: vi.fn(testDesktopApiMock.setOneShotBank),
    importUserSample: vi.fn(testDesktopApiMock.importUserSample),
    previewLoopPattern: vi.fn(testDesktopApiMock.previewLoopPattern),
    listRhythmSamples: vi.fn(testDesktopApiMock.listRhythmSamples),
    getRhythmPacksCatalog: vi.fn(testDesktopApiMock.getRhythmPacksCatalog),
    downloadRhythmPack: vi.fn(testDesktopApiMock.downloadRhythmPack),
    deleteRhythmPack: vi.fn(testDesktopApiMock.deleteRhythmPack),
    listenToRhythmPackProgress: vi.fn(testDesktopApiMock.listenToRhythmPackProgress),
    // Cerrar la app: la X no existe en los tests y salir no debe matar vitest.
    listenToAppCloseRequested: vi.fn(async () => () => {}),
    exitApp: vi.fn(async () => {}),
    cancelAppClose: vi.fn(async () => {}),
    // Video: libmpv is never there in tests; the feature must cope.
    getVideoMediaStatus: vi.fn(async () => ({
      supportedPlatform: true,
      available: false,
      reason: "libmpv not loaded in tests",
    })),
    listVideoAssets: vi.fn(async () => []),
    deleteVideoAsset: vi.fn(async () => []),
    getVideoThumbnails: vi.fn(async () => null),
    listenToVideoThumbnailsReady: vi.fn(async () => () => {}),
    getVideoOutputStatus: vi.fn(async () => ({
      state: { state: "disabled" },
      visibleSlot: "a",
      players: [],
      brightness: 0,
      sharesAppDisplay: false,
      monitorName: null,
      opens: 0,
    })),
    listenToVideoOutputStatus: vi.fn(async () => () => {}),
    listVideoDisplays: vi.fn(async () => []),
    applyVideoOutputSettings: vi.fn(async () => undefined),
    identifyVideoDisplays: vi.fn(async () => undefined),
    showVideoTestPattern: vi.fn(async () => undefined),
    getVideoSyncStats: vi.fn(async () => null),
    setVideoCalibration: vi.fn(async () => undefined),
    setVideoScrub: vi.fn(async () => undefined),
    extractVideoAudio: vi.fn(async () => null),
    getVideoExportPayload: vi.fn(async () => ({ count: 0, bytes: 0 })),
    videoLiveAction: vi.fn(async () => ({ forcedBlack: false, forcedIdle: false, outputEnabled: false })),
    getVideoLiveState: vi.fn(async () => ({ forcedBlack: false, forcedIdle: false, outputEnabled: false })),
    listenToVideoLiveState: vi.fn(async () => () => {}),
    listenToVideoAudioExtractProgress: vi.fn(async () => () => {}),
    getTransportSnapshot: vi.fn(testDesktopApiMock.getTransportSnapshot),
    getSongView: vi.fn(testDesktopApiMock.getSongView),
    getWaveformSummaries: vi.fn(testDesktopApiMock.getWaveformSummaries),
    getLibraryWaveformSummaries: vi.fn(testDesktopApiMock.getLibraryWaveformSummaries),
    getLibraryAssets: vi.fn(testDesktopApiMock.getLibraryAssets),
    getLibraryFolders: vi.fn(testDesktopApiMock.getLibraryFolders),
    getDesktopPerformanceSnapshot: vi.fn(testDesktopApiMock.getDesktopPerformanceSnapshot),
    getSettings: vi.fn(testDesktopApiMock.getSettings),
    saveSettings: vi.fn(testDesktopApiMock.saveSettings),
    updateAudioSettings: vi.fn(testDesktopApiMock.updateAudioSettings),
    getAudioOutputDevices: vi.fn(testDesktopApiMock.getAudioOutputDevices),
    getMidiInputs: vi.fn(testDesktopApiMock.getMidiInputs),
    reportUiRenderMetric: vi.fn(testDesktopApiMock.reportUiRenderMetric),
    createSong: vi.fn(testDesktopApiMock.createSong),
    saveProject: vi.fn(testDesktopApiMock.saveProject),
    saveProjectAs: vi.fn(testDesktopApiMock.saveProjectAs),
    undoAction: vi.fn(testDesktopApiMock.undoAction),
    redoAction: vi.fn(testDesktopApiMock.redoAction),
    updateSongTempo: vi.fn(testDesktopApiMock.updateSongTempo),
    upsertSongTempoMarker: vi.fn(testDesktopApiMock.upsertSongTempoMarker),
    deleteSongTempoMarker: vi.fn(testDesktopApiMock.deleteSongTempoMarker),
    setSongTempoMarkerRamp: vi.fn(testDesktopApiMock.setSongTempoMarkerRamp),
    applySongChangesAt: vi.fn(testDesktopApiMock.applySongChangesAt),
    getSongSectionsPreview: vi.fn(testDesktopApiMock.getSongSectionsPreview),
    createMedley: vi.fn(testDesktopApiMock.createMedley),
    setSongClickTempoAt: vi.fn(testDesktopApiMock.setSongClickTempoAt),
    listUnusedLibraryAssets: vi.fn(testDesktopApiMock.listUnusedLibraryAssets),
    deleteUnusedLibraryAssets: vi.fn(testDesktopApiMock.deleteUnusedLibraryAssets),
    setSongsMedley: vi.fn(testDesktopApiMock.setSongsMedley),
    setSongRegionInfo: vi.fn(testDesktopApiMock.setSongRegionInfo),
    deleteSongPitchChange: vi.fn(testDesktopApiMock.deleteSongPitchChange),
    updateSongPitchChange: vi.fn(testDesktopApiMock.updateSongPitchChange),
    listCustomVoiceCues: vi.fn(testDesktopApiMock.listCustomVoiceCues),
    openCustomCuesFolder: vi.fn(testDesktopApiMock.openCustomCuesFolder),
    importCustomVoiceCues: vi.fn(testDesktopApiMock.importCustomVoiceCues),
    deleteCustomVoiceCue: vi.fn(testDesktopApiMock.deleteCustomVoiceCue),
    renameCustomVoiceCue: vi.fn(testDesktopApiMock.renameCustomVoiceCue),
    previewCustomVoiceCue: vi.fn(testDesktopApiMock.previewCustomVoiceCue),
    insertSongSpeedPoint: vi.fn(testDesktopApiMock.insertSongSpeedPoint),
    setSongSpeedBpm: vi.fn(testDesktopApiMock.setSongSpeedBpm),
    setSongSpeedRamp: vi.fn(testDesktopApiMock.setSongSpeedRamp),
    setSongTempoMarkerSpeed: vi.fn(testDesktopApiMock.setSongTempoMarkerSpeed),
    moveSongSpeedPoint: vi.fn(testDesktopApiMock.moveSongSpeedPoint),
    openProject: vi.fn(testDesktopApiMock.openProject),
    pickAndImportSong: vi.fn(testDesktopApiMock.pickAndImportSong),
    pickAndImportExternalProject: vi.fn(testDesktopApiMock.pickAndImportExternalProject),
    pickAndImportExternalProjectIntoSession: vi.fn(
      testDesktopApiMock.pickAndImportExternalProjectIntoSession,
    ),
    importLibraryAssetsFromDialog: vi.fn(testDesktopApiMock.importLibraryAssetsFromDialog),
    importAudioFilesFromPaths: vi.fn(testDesktopApiMock.importAudioFilesFromPaths),
    importAudioFilesFromBytes: vi.fn(testDesktopApiMock.importAudioFilesFromBytes),
    importSongPackage: vi.fn(testDesktopApiMock.importSongPackage),
    importSongPackageFromPathWithProgress: vi.fn(
      testDesktopApiMock.importSongPackageFromPathWithProgress,
    ),
    deleteLibraryAsset: vi.fn(testDesktopApiMock.deleteLibraryAsset),
    moveLibraryAsset: vi.fn(testDesktopApiMock.moveLibraryAsset),
    createLibraryFolder: vi.fn(testDesktopApiMock.createLibraryFolder),
    renameLibraryFolder: vi.fn(testDesktopApiMock.renameLibraryFolder),
    deleteLibraryFolder: vi.fn(testDesktopApiMock.deleteLibraryFolder),
    playTransport: vi.fn(testDesktopApiMock.playTransport),
    pauseTransport: vi.fn(testDesktopApiMock.pauseTransport),
    stopTransport: vi.fn(testDesktopApiMock.stopTransport),
    seekTransport: vi.fn(testDesktopApiMock.seekTransport),
    scheduleMarkerJump: vi.fn(testDesktopApiMock.scheduleMarkerJump),
    scheduleRegionJump: vi.fn(testDesktopApiMock.scheduleRegionJump),
    cancelMarkerJump: vi.fn(testDesktopApiMock.cancelMarkerJump),
    moveClip: vi.fn(testDesktopApiMock.moveClip),
    moveClipLive: vi.fn(testDesktopApiMock.moveClipLive),
    moveClipsBatch: vi.fn(testDesktopApiMock.moveClipsBatch),
    moveClipsLiveBatch: vi.fn(testDesktopApiMock.moveClipsLiveBatch),
    deleteClip: vi.fn(testDesktopApiMock.deleteClip),
    updateClipWindow: vi.fn(testDesktopApiMock.updateClipWindow),
    updateClipFades: vi.fn(testDesktopApiMock.updateClipFades),
    updateClipGain: vi.fn(testDesktopApiMock.updateClipGain),
    duplicateClip: vi.fn(testDesktopApiMock.duplicateClip),
    splitClip: vi.fn(testDesktopApiMock.splitClip),
    createSongRegion: vi.fn(testDesktopApiMock.createSongRegion),
    createEmptySong: vi.fn(testDesktopApiMock.createEmptySong),
    updateSongRegion: vi.fn(testDesktopApiMock.updateSongRegion),
    captureSongStructure: vi.fn(testDesktopApiMock.captureSongStructure),
    saveSongArrangement: vi.fn(testDesktopApiMock.saveSongArrangement),
    applySongArrangement: vi.fn(testDesktopApiMock.applySongArrangement),
    deleteSongArrangement: vi.fn(testDesktopApiMock.deleteSongArrangement),
    resetArrangementBlock: vi.fn(testDesktopApiMock.resetArrangementBlock),
    discardSongStructure: vi.fn(testDesktopApiMock.discardSongStructure),
    updateLiveClipGain: vi.fn(testDesktopApiMock.updateLiveClipGain),
    updateLiveRegionMasterGain: vi.fn(testDesktopApiMock.updateLiveRegionMasterGain),
    updateSongRegionMasterGain: vi.fn(testDesktopApiMock.updateSongRegionMasterGain),
    deleteSongRegion: vi.fn(testDesktopApiMock.deleteSongRegion),
    upsertAutomationCue: vi.fn(testDesktopApiMock.upsertAutomationCue),
    deleteAutomationCue: vi.fn(testDesktopApiMock.deleteAutomationCue),
    upsertMixScene: vi.fn(testDesktopApiMock.upsertMixScene),
    deleteMixScene: vi.fn(testDesktopApiMock.deleteMixScene),
    reorderMixScenes: vi.fn(testDesktopApiMock.reorderMixScenes),
    triggerMixScene: vi.fn(testDesktopApiMock.triggerMixScene),
    addAutomationTrack: vi.fn(testDesktopApiMock.addAutomationTrack),
    removeAutomationTrack: vi.fn(testDesktopApiMock.removeAutomationTrack),
    setAutomationTrackPosition: vi.fn(testDesktopApiMock.setAutomationTrackPosition),
    toggleVamp: vi.fn(testDesktopApiMock.toggleVamp),
    createSectionMarker: vi.fn(testDesktopApiMock.createSectionMarker),
    updateSectionMarker: vi.fn(testDesktopApiMock.updateSectionMarker),
    deleteSectionMarker: vi.fn(testDesktopApiMock.deleteSectionMarker),
    assignSectionMarkerDigit: vi.fn(testDesktopApiMock.assignSectionMarkerDigit),
    createTrack: vi.fn(testDesktopApiMock.createTrack),
    createClip: vi.fn(testDesktopApiMock.createClip),
    createClipsBatch: vi.fn(testDesktopApiMock.createClipsBatch),
    createClipsWithAutoTracks: vi.fn(
      testDesktopApiMock.createClipsWithAutoTracks,
    ),
    createAudioTracksWithClips: vi.fn(
      testDesktopApiMock.createAudioTracksWithClips,
    ),
    moveClipToTrack: vi.fn(testDesktopApiMock.moveClipToTrack),
    moveTrack: vi.fn(testDesktopApiMock.moveTrack),
    updateTrack: vi.fn(testDesktopApiMock.updateTrack),
    updateTrackMixRealtime: vi.fn(testDesktopApiMock.updateTrackMixRealtime),
    commitTrackMixChange: vi.fn(testDesktopApiMock.commitTrackMixChange),
    setMetronomeEnabledRealtime: vi.fn(testDesktopApiMock.setMetronomeEnabledRealtime),
    setMetronomeVolumeRealtime: vi.fn(testDesktopApiMock.setMetronomeVolumeRealtime),
    setVoiceGuideVolumeRealtime: vi.fn(testDesktopApiMock.setVoiceGuideVolumeRealtime),
    setPadVolumeRealtime: vi.fn(testDesktopApiMock.setPadVolumeRealtime),
    getInstalledLanguages: vi.fn(testDesktopApiMock.getInstalledLanguages),
    getLanguagesCatalog: vi.fn(testDesktopApiMock.getLanguagesCatalog),
    downloadLanguage: vi.fn(testDesktopApiMock.downloadLanguage),
    deleteLanguage: vi.fn(testDesktopApiMock.deleteLanguage),
    listenToLanguageDownloadProgress: vi.fn(testDesktopApiMock.listenToLanguageDownloadProgress),
    getPadsCatalog: vi.fn(testDesktopApiMock.getPadsCatalog),
    downloadPad: vi.fn(testDesktopApiMock.downloadPad),
    deletePad: vi.fn(testDesktopApiMock.deletePad),
    setPadConfigRealtime: vi.fn(testDesktopApiMock.setPadConfigRealtime),
    loadPadKey: vi.fn(testDesktopApiMock.loadPadKey),
    listenToPadDownloadProgress: vi.fn(testDesktopApiMock.listenToPadDownloadProgress),
    deleteTrack: vi.fn(testDesktopApiMock.deleteTrack),
  };
});

export function interpolate(template: string, values: Record<string, number | string>) {
  return Object.entries(values).reduce(
    (result, [key, value]) => result.replaceAll(`{{${key}}}`, String(value)),
    template,
  );
}

export function escapeRegExp(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function textMatcher(text: string) {
  return new RegExp(escapeRegExp(text), "i");
}

/** Switches view through the toolbar's view menu, by the item's "Open … view" label. */
export async function chooseView(label: string) {
  await rtlAct(async () => {
    rtlFireEvent.click(rtlScreen.getByRole("button", { name: textMatcher(en.liveView.chooseView) }));
  });
  await rtlAct(async () => {
    rtlFireEvent.click(rtlScreen.getByRole("menuitemradio", { name: textMatcher(label) }));
  });
}

export function clipAddedMatcher(name: string) {
  return textMatcher(interpolate(en.transport.status.clipAdded, { name }));
}

export function trackCreatedMatcher(name: string) {
  return textMatcher(interpolate(en.transport.status.trackCreated, { name }));
}

export function trackDeletedMatcher(name: string) {
  return textMatcher(interpolate(en.transport.status.trackDeleted, { name }));
}

export function jumpNextMarkerMatcher(name: string) {
  return textMatcher(interpolate(en.transport.status.jumpNextMarker, { name }));
}

export function pendingJumpMatcher(markerName: string, trigger: string) {
  return textMatcher(interpolate(en.transport.shell.pendingJump, { markerName, trigger }));
}

export async function chooseMarkerJumpMode(modeLabel: string) {
  const markerJumpSettings = await screen.findByRole("button", {
    name: textMatcher(`${en.timelineToolbar.markerJumpLabel} settings`),
  });
  await act(async () => {
    fireEvent.click(markerJumpSettings);
  });

  const modeButton = await screen.findByRole("button", { name: textMatcher(modeLabel) });
  await act(async () => {
    fireEvent.click(modeButton);
  });
}

export async function chooseSongJumpTrigger(triggerLabel: string) {
  const songSettings = await screen.findByRole("button", {
    name: textMatcher(`${en.timelineToolbar.songTransitionLabel} settings`),
  });
  await act(async () => {
    fireEvent.click(songSettings);
  });

  const triggerButton = await screen.findByRole("button", { name: textMatcher(triggerLabel) });
  await act(async () => {
    fireEvent.click(triggerButton);
  });
}

beforeEach(async () => {
  nativeDragDropHandler = null;
  mockNativeWebviewPosition = { x: 0, y: 0 };
  Object.defineProperty(window, "PointerEvent", {
    configurable: true,
    value: originalPointerEvent,
  });
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: vi.fn(() => null),
  });
  resetTestDesktopApiMock();
  useMeterStore.setState(INITIAL_METER_STATE);
  useClipVolumeStore.setState({ clipIds: [], draft: null });
  useGeneralFollowStore.setState({ focus: 1 });
  useChartStyleStore.setState({ style: DEFAULT_CHART_STYLE });
  useChartSourceStore.setState({ ...INITIAL_CHART_SOURCE_STATE });
  useChartImportStore.setState({ session: null });
  usePlanImportStore.setState({ open: false });
  useGuideTrackPromptStore.setState({ ...INITIAL_GUIDE_TRACK_PROMPT_STATE });
  useMixerFilterStore.setState({ filterActiveSong: true });
  useChartEditorStore.setState({ session: null });
  useTransportStore.setState({
    playback: null,
    optimisticMix: {},
    pendingAudioImports: [],
  });
  // `song` moved out of component state into a store, so it now survives
  // unmount — without this reset each test would inherit the previous test's
  // project.
  useSongStore.setState({ song: null });
  useTimelineUIStore.setState({
    cameraX: 0,
    returnViewMode: null,
    zoomLevel: TIMELINE_DEFAULT_ZOOM_LEVEL,
    trackHeight: TIMELINE_DEFAULT_TRACK_HEIGHT,
    selectedTrackIds: [],
    selectedClipId: null,
    selectedClipIds: [],
    selectedSectionId: null,
    selectedTempoMarkerId: null,
    selectedTimeSignatureMarkerId: null,
    selectedMarkers: [],
    markerSelectionAnchor: null,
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
    viewMode: DEFAULT_VIEW_MODE,
  });
  // La guia interactiva arranca sola la primera vez y su store sobrevive al
  // desmontaje: sin marcarla como vista, el overlay taparia la UI en cada test
  // que renderice <App />. `shouldAutoStartLandingTour` tambien mira
  // import.meta.env.MODE, pero este reset es la red que no depende del entorno.
  useTourStore.setState({
    activeTourId: null,
    stepIndex: 0,
    steps: [],
    progress: {
      landing: "dismissed",
      workspace: "dismissed",
      daw: "dismissed",
      live: "dismissed",
    },
    isMenuOpen: false,
    menuOpenedByOffer: false,
    sessionOfferDeclined: [],
  });

  // Un store sobrevive al desmontaje, asi que sin esto una prueba que conecte
  // la nube dejaria a la siguiente creyendose ya conectada.
  useCloudStore.getState().reset();
  // El modal de renderizar se abre desde un store; sin cerrarlo, una prueba
  // que lo abra lo dejaria abierto encima de la siguiente.
  useRenderStore.setState({ target: null });
  useReferenceExportStore.setState({ target: null });
  useLevelSongsStore.setState({ open: false });
  resetCueLibraryStore();
  resetCommunityStore();
  resetApplyCuesStore();
  resetCueImportStore();
  useCollectFilesStore.setState({ open: false });
  useLanguagesStore.setState(INITIAL_LANGUAGES_STATE);
  useMixSceneEditorStore.setState({ open: false });
  useTrackEqStore.setState({ openTrackId: null });
  useSongAnalysisStore.setState({ target: null });
  useBatchSongAnalysisStore.setState({ open: false });
  useNetworkSessionStore.setState(INITIAL_NETWORK_SESSION_STATE);
  useRedundancyStore.setState(INITIAL_REDUNDANCY_STATE);
  useMcpStore.setState(INITIAL_MCP_STATE);
  useLyricsStore.setState(INITIAL_LYRICS_STATE);
  resetPendingPitchStore();
  // Video selection and library, and the canvas thumbnail/preview registry.
  useVideoStore.setState(INITIAL_VIDEO_STATE);
  resetVideoCanvasState();
  // Arreglos: el diálogo de la guardia y el editor viven en un store.
  useStructureStore.setState(INITIAL_STRUCTURE_STATE);
  // Ventana de filas de pista: sin métricas = montar todas.
  useTrackRowWindowStore.setState({
    metrics: null,
    pressedTrackId: null,
    focusedTrackId: null,
    onRowsMounted: null,
  });
  // Vista Setlist: pestañas, cajón de edición y alto del mezclador.
  useSetlistStore.setState(INITIAL_SETLIST_STATE);
  // Panel Ritmo (plan drum-loops): biblioteca, estado vivo y paso.
  useRhythmStore.getState().reset();
  useMidiBankStore.setState({ active: false, offset: 0, trackIds: [] });
  // Indicadores de preparación: sin esto un «Preparando audio…» quedaría
  // encendido para la prueba siguiente.
  usePreparationStatusStore.setState(INITIAL_PREPARATION_STATUS);
  vi.clearAllMocks();
  vi.restoreAllMocks();
  await i18n.changeLanguage("en");
});

afterEach(() => {
  Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
  cleanup();
});

export function disablePointerEventSupport() {
  Object.defineProperty(window, "PointerEvent", {
    configurable: true,
    value: undefined,
  });
}

export async function emitNativeDropEvent(event: MockWebviewDragDropEvent) {
  await waitFor(() => {
    expect(nativeDragDropHandler).toBeTruthy();
  });

  await act(async () => {
    nativeDragDropHandler?.(event);
  });
}

export function getExternalDropGuide(container: HTMLElement) {
  return Array.from(container.querySelectorAll('[aria-hidden="true"]')).find(
    (element): element is HTMLElement =>
      element instanceof HTMLElement &&
      (element.style.width === "1px" || element.style.width === "2px"),
  ) ?? null;
}

export function getLibraryAssetRow(container: HTMLElement, fileName: string) {
  return Array.from(container.querySelectorAll(".lt-library-asset")).find(
    (element): element is HTMLElement => element instanceof HTMLElement && element.getAttribute("title") === fileName,
  ) ?? null;
}

export function createFileList(files: File[]) {
  return {
    item: (index: number) => files[index] ?? null,
    ...files,
  } as unknown as FileList;
}

export function createExternalFileDataTransfer(files: File[]) {
  return {
    dropEffect: "",
    effectAllowed: "",
    files: createFileList(files),
    types: ["Files"],
    getData: vi.fn(() => ""),
    setData: vi.fn(),
  };
}

export function createTestFile(fileName: string, bytes: number[], type = "application/octet-stream") {
  const file = new File([Uint8Array.from(bytes)], fileName, { type });
  Object.defineProperty(file, "arrayBuffer", {
    configurable: true,
    value: async () => Uint8Array.from(bytes).buffer,
  });
  return file;
}

export function attachNativePath(file: File, path: string) {
  Object.defineProperty(file, "path", {
    configurable: true,
    value: path,
  });
  return file as File & { path: string };
}

export async function renderApp() {
  const view = render(<App />);
  await screen.findByText(textMatcher(en.transport.status.readyDesktop));
  await waitFor(() => {
    expect(
      document.querySelector(".lt-track-lane-row") ??
      document.querySelector(".lt-track-list"),
    ).toBeTruthy();
  });
  return view;
}

export async function openLibraryPanel() {
  const libraryButton = screen.getByRole("button", { name: textMatcher(en.transport.shell.library) });
  await act(async () => {
    fireEvent.click(libraryButton);
  });
  await screen.findByLabelText(textMatcher(en.library.panelAria));
}

export async function submitPromptDialog(value: string) {
  const dialog = await screen.findByRole("dialog");
  const input = within(dialog).getByRole("textbox");
  await act(async () => {
    fireEvent.change(input, { target: { value } });
    fireEvent.click(within(dialog).getByRole("button", { name: textMatcher(en.common.ok) }));
  });
}

export async function acceptConfirmDialog() {
  const dialog = await screen.findByRole("dialog");
  await act(async () => {
    fireEvent.click(within(dialog).getByRole("button", { name: textMatcher(en.common.ok) }));
  });
}

export function mockRulerBounds(container: HTMLElement) {
  const rulerTrack = container.querySelector(".lt-ruler-track") as HTMLDivElement | null;
  expect(rulerTrack).toBeTruthy();

  Object.defineProperty(rulerTrack, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left: 0,
      right: 1200,
      top: 0,
      bottom: 86,
      width: 1200,
      height: 86,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }),
  });
}

export function mockTimelineShellMetrics(container: HTMLElement, width = 1400) {
  const shell = container.querySelector(".lt-timeline-shell") as HTMLDivElement | null;
  expect(shell).toBeTruthy();

  Object.defineProperty(shell, "clientWidth", {
    configurable: true,
    value: width,
  });

  Object.defineProperty(shell, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left: 0,
      right: width,
      top: 0,
      bottom: 500,
      width,
      height: 500,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }),
  });

  Object.defineProperty(shell, "scrollLeft", {
    configurable: true,
    writable: true,
    value: 0,
  });

  return shell as HTMLDivElement;
}

export function mockLaneBounds(container: HTMLElement, width = 1140) {
  const lanes = Array.from(container.querySelectorAll(".lt-track-lane")) as HTMLDivElement[];
  expect(lanes.length).toBeGreaterThan(0);

  lanes.forEach((lane, index) => {
    const top = 120 + index * 84;
    Object.defineProperty(lane, "getBoundingClientRect", {
      configurable: true,
      value: () => ({
        left: 260,
        right: 260 + width,
        top,
        bottom: top + 78,
        width,
        height: 78,
        x: 260,
        y: top,
        toJSON: () => ({}),
      }),
    });
  });
}

export function mockTrackListBounds(container: HTMLElement, width = 1400, height = 500) {
  const trackList = container.querySelector(".lt-track-list") as HTMLDivElement | null;
  const scrollViewport = container.querySelector(".lt-timeline-scroll-viewport") as HTMLDivElement | null;
  expect(trackList).toBeTruthy();
  const rows = Array.from(container.querySelectorAll(".lt-track-lane-row")) as HTMLDivElement[];
  const headerRows = Array.from(container.querySelectorAll(".lt-track-header-row")) as HTMLDivElement[];

  Object.defineProperty(trackList, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left: 0,
      right: width,
      top: 64,
      bottom: 64 + height,
      width,
      height,
      x: 0,
      y: 64,
      toJSON: () => ({}),
    }),
  });

  Object.defineProperty(trackList, "scrollTop", {
    configurable: true,
    writable: true,
    value: 0,
  });

  if (scrollViewport) {
    Object.defineProperty(scrollViewport, "getBoundingClientRect", {
      configurable: true,
      value: () => ({
        left: 0,
        right: width,
        top: 64,
        bottom: 64 + height,
        width,
        height,
        x: 0,
        y: 64,
        toJSON: () => ({}),
      }),
    });

    Object.defineProperty(scrollViewport, "clientWidth", {
      configurable: true,
      value: width,
    });

    Object.defineProperty(scrollViewport, "clientHeight", {
      configurable: true,
      value: height,
    });

    Object.defineProperty(scrollViewport, "scrollTop", {
      configurable: true,
      writable: true,
      value: 0,
    });
  }

  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: vi.fn((x: number, y: number) => {
      const rowIndex = rows.findIndex((_, index) => {
        const top = 120 + index * 84;
        return y >= top && y <= top + 78;
      });

      if (rowIndex < 0) {
        return null;
      }

      return x < 260 ? headerRows[rowIndex] ?? rows[rowIndex] ?? null : rows[rowIndex] ?? headerRows[rowIndex] ?? null;
    }),
  });
}

export function mockTimelinePaneBounds(container: HTMLElement, width = 1400, height = 500) {
  const pane = container.querySelector(".lt-timeline-canvas-pane") as HTMLDivElement | null;
  expect(pane).toBeTruthy();

  Object.defineProperty(pane, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      left: 0,
      right: width,
      top: 0,
      bottom: height,
      width,
      height,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }),
  });
}

export function getTrackHeader(container: HTMLElement, trackName: string) {
  const header = Array.from(container.querySelectorAll(".lt-track-header")).find((candidate) =>
    candidate.textContent?.includes(trackName),
  );
  expect(header).toBeTruthy();
  return header as HTMLDivElement;
}

export function getTrackLaneRow(container: HTMLElement, trackName: string) {
  const headerRow = getTrackHeader(container, trackName).closest(".lt-track-header-row") as HTMLDivElement | null;
  expect(headerRow).toBeTruthy();

  const trackId = headerRow?.dataset.trackId ?? null;
  expect(trackId).toBeTruthy();

  const laneRow = container.querySelector(`.lt-track-lane-row[data-track-id="${trackId}"]`) as HTMLDivElement | null;
  expect(laneRow).toBeTruthy();
  return laneRow as HTMLDivElement;
}

export function getLibraryAssetButton(fileName: string) {
  const assetButton = document.querySelector(`.lt-library-asset[aria-label="${fileName}"]`);
  expect(assetButton).toBeTruthy();
  return assetButton as HTMLButtonElement;
}

export function mockTrackRowDragGeometry(container: HTMLElement) {
  const rows = Array.from(container.querySelectorAll(".lt-track-lane-row")) as HTMLDivElement[];
  const headerRows = Array.from(container.querySelectorAll(".lt-track-header-row")) as HTMLDivElement[];
  expect(rows.length).toBeGreaterThan(0);
  expect(headerRows.length).toBeGreaterThan(0);

  rows.forEach((row, index) => {
    const top = 120 + index * 84;
    Object.defineProperty(row, "getBoundingClientRect", {
      configurable: true,
      value: () => ({
        left: 0,
        right: 1400,
        top,
        bottom: top + 78,
        width: 1400,
        height: 78,
        x: 0,
        y: top,
        toJSON: () => ({}),
      }),
    });
  });

  headerRows.forEach((row, index) => {
    const top = 120 + index * 84;
    Object.defineProperty(row, "getBoundingClientRect", {
      configurable: true,
      value: () => ({
        left: 0,
        right: 260,
        top,
        bottom: top + 78,
        width: 260,
        height: 78,
        x: 0,
        y: top,
        toJSON: () => ({}),
      }),
    });
  });

  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: vi.fn((x: number, y: number) => {
      const rowIndex = rows.findIndex((_, index) => {
        const top = 120 + index * 84;
        return y >= top && y <= top + 78;
      });

      if (rowIndex < 0) {
        return null;
      }

      return x < 260 ? headerRows[rowIndex] ?? rows[rowIndex] ?? null : rows[rowIndex] ?? headerRows[rowIndex] ?? null;
    }),
  });
}


export { emitWaveformReadyForTest, testDesktopApiMock };
