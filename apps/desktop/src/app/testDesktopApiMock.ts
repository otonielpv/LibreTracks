import {
  getCumulativeMusicalPosition,
  type TimelineRegion,
} from "../features/transport/timeline/timelineMath";
// Runtime values come from the shared models, never from desktopApi: this file
// IS the mock of desktopApi, and importing a value from the module being mocked
// deadlocks vite-node while it loads. No error, no timeout: every src/app test
// just hangs forever. Type-only imports from desktopApi below are fine.
import { getEffectiveBpmAt, markerCategory } from "@libretracks/shared/models";
import type {
  AppSettings,
  DrumKit,
  DrumSampleRef,
  LoopPattern,
  OneShotSet,
  RhythmLibrary,
  RhythmMeterPayload,
  RhythmSampleEntry,
  RhythmPacksCatalog,
  RhythmPackProgress,
  UserSampleKind,
  AutomationCueSummary,
  MixSceneMode,
  MixSceneSummary,
  AudioDeviceStatusEvent,
  AudioMeterLevel,
  AudioOutputDevices,
  CreateClipArgs,
  JumpTriggerLabel,
  LibraryAssetSummary,
  LibraryImportProgressEvent,
  MarkerKind,
  OpenWithFile,
  PadDownloadProgressEvent,
  PendingJumpSummary,
  ProjectLoadProgressEvent,
  RegionMeterLevel,
  SectionMarkerSummary,
  SongRegionSummary,
  SongStructureSummary,
  SongPackageImportResponse,
  SongView,
  TempoMarkerSummary,
  TrackKind,
  TrackSummary,
  TransitionTypeLabel,
  TransportLifecycleEvent,
  TransportSnapshot,
  WaveformProgressEvent,
  WaveformReadyEvent,
  WaveformSummaryDto,
} from "../features/transport/desktopApi";

type PlaybackState = TransportSnapshot["playbackState"];

type DesktopApiMockState = {
  appSettings: AppSettings;
  audioOutputDevices: AudioOutputDevices;
  midiInputs: string[];
  libraryAssets: LibraryAssetSummary[];
  libraryFolders: string[];
  activeVamp: TransportSnapshot["activeVamp"];
  pendingMarkerJump: PendingJumpSummary | null;
  pendingAutomationCue: TransportSnapshot["pendingAutomationCue"];
  /** Mix scenes engaged by hand, in engage order (the backend's latches). */
  activeMixSceneIds: string[];
  playbackPositionSeconds: number;
  playbackState: PlaybackState;
  projectRevision: number;
  song: SongView;
  songDir: string;
  songFilePath: string;
  waveforms: Record<string, WaveformSummaryDto>;
};

const SONG_TEMPO_REGION_VISUAL_END_SECONDS = 1_000_000;
const MOCK_SONG_DIR = "C:/mock/session";
const MOCK_SONG_FILE_PATH = `${MOCK_SONG_DIR}/song.ltsession`;

let state = buildInitialState();
let idCounter = 0;
let waveformReadyListeners: Array<(event: WaveformReadyEvent) => void> = [];
let waveformProgressListeners: Array<(event: WaveformProgressEvent) => void> =
  [];

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function nextId(prefix: string) {
  idCounter += 1;
  return `${prefix}-${idCounter}`;
}

function nextRevision() {
  state.projectRevision += 1;
  state.song.projectRevision = state.projectRevision;
  return state.projectRevision;
}

function sortLibraryAssets(assets: LibraryAssetSummary[]) {
  return [...assets].sort((left, right) => {
    const leftFolder = (left.folderPath ?? "").toLowerCase();
    const rightFolder = (right.folderPath ?? "").toLowerCase();
    return (
      leftFolder.localeCompare(rightFolder) ||
      left.fileName.localeCompare(right.fileName)
    );
  });
}

function addImportedPackageAsset() {
  const asset = {
    fileName: "session-package.wav",
    filePath: "audio/session-package.wav",
    durationSeconds: 32,
    isMissing: false,
    folderPath: null,
  } satisfies LibraryAssetSummary;

  if (
    !state.libraryAssets.some(
      (existing) => existing.filePath === asset.filePath,
    )
  ) {
    state.libraryAssets.push(asset);
    state.libraryAssets = sortLibraryAssets(state.libraryAssets);
  }
}

function buildWaveformSummary(
  waveformKey: string,
  durationSeconds: number,
): WaveformSummaryDto {
  const bucketCount = 96;
  const minPeaks: number[] = [];
  const maxPeaks: number[] = [];

  for (let index = 0; index < bucketCount; index += 1) {
    const progress = index / Math.max(1, bucketCount - 1);
    const amplitude =
      0.12 +
      Math.abs(Math.sin(progress * 18)) * 0.28 +
      Math.abs(Math.cos(progress * 5)) * 0.08;
    maxPeaks.push(Math.min(0.92, amplitude));
    minPeaks.push(-Math.min(0.92, amplitude));
  }

  return {
    waveformKey,
    version: 1,
    durationSeconds,
    sampleRate: 48_000,
    lods: [
      {
        resolutionFrames: 2_048,
        bucketCount,
        minPeaks,
        maxPeaks,
      },
    ],
  };
}

function buildInitialSong(): SongView {
  return normalizeSong({
    id: "song-demo",
    title: "LibreTracks Session",
    artist: "Demo Ensemble",
    key: "Am",
    bpm: 120,
    timeSignature: "4/4",
    durationSeconds: 180,
    tempoMarkers: [],
    timeSignatureMarkers: [],
    regions: [
      {
        id: "region-1",
        name: "LibreTracks Session",
        startSeconds: 0,
        endSeconds: 180,
        transposeSemitones: 0,
        key: null,
        warpEnabled: false,
        warpSourceBpm: null,
        master: { gain: 1.0 },
        compactColumnWidthRem: null,
      },
    ],
    tracks: [
      {
        id: "track-folder-rhythm",
        name: "Rhythm",
        kind: "folder",
        parentTrackId: null,
        depth: 0,
        hasChildren: true,
        volume: 0.92,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-drums",
        name: "Drums",
        kind: "audio",
        parentTrackId: "track-folder-rhythm",
        depth: 1,
        hasChildren: false,
        volume: 0.88,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-bass",
        name: "Bass",
        kind: "audio",
        parentTrackId: "track-folder-rhythm",
        depth: 1,
        hasChildren: false,
        volume: 0.84,
        pan: -0.04,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-folder-guide",
        name: "Guide",
        kind: "folder",
        parentTrackId: null,
        depth: 0,
        hasChildren: true,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-click",
        name: "Click",
        kind: "audio",
        parentTrackId: "track-folder-guide",
        depth: 1,
        hasChildren: false,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-vocal",
        name: "Guide Vox",
        kind: "audio",
        parentTrackId: "track-folder-guide",
        depth: 1,
        hasChildren: false,
        volume: 0.8,
        pan: 0.08,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
      {
        id: "track-keys",
        name: "Keys",
        kind: "audio",
        parentTrackId: null,
        depth: 0,
        hasChildren: false,
        volume: 0.78,
        pan: 0.12,
        muted: false,
        solo: false,
        audioTo: "master",
        transposeEnabled: false,
      },
    ],
    clips: [
      {
        id: "clip-drums",
        trackId: "track-drums",
        trackName: "Drums",
        filePath: "audio/drums.wav",
        waveformKey: "audio/drums.wav",
        isMissing: false,
        timelineStartSeconds: 0,
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: 180,
        sourceDurationSeconds: 180,
        durationSeconds: 180,
        gain: 1,
      },
      {
        id: "clip-bass",
        trackId: "track-bass",
        trackName: "Bass",
        filePath: "audio/bass.wav",
        waveformKey: "audio/bass.wav",
        isMissing: false,
        timelineStartSeconds: 8,
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: 164,
        sourceDurationSeconds: 164,
        durationSeconds: 164,
        gain: 0.94,
      },
      {
        id: "clip-click",
        trackId: "track-click",
        trackName: "Click",
        filePath: "audio/click.wav",
        waveformKey: "audio/click.wav",
        isMissing: false,
        timelineStartSeconds: 0,
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: 180,
        sourceDurationSeconds: 180,
        durationSeconds: 180,
        gain: 1,
      },
      {
        id: "clip-vocal",
        trackId: "track-vocal",
        trackName: "Guide Vox",
        filePath: "audio/guide.wav",
        waveformKey: "audio/guide.wav",
        isMissing: false,
        timelineStartSeconds: 12,
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: 140,
        sourceDurationSeconds: 140,
        durationSeconds: 140,
        gain: 0.86,
      },
    ],
    sectionMarkers: [
      { id: "section-intro", name: "Intro", startSeconds: 0, digit: 1 },
      { id: "section-verse", name: "Verse", startSeconds: 24, digit: 2 },
      { id: "section-bridge", name: "Bridge", startSeconds: 72, digit: 3 },
      { id: "section-outro", name: "Outro", startSeconds: 108, digit: 4 },
    ],
    projectRevision: 1,
  });
}

function buildEmptySong(): SongView {
  return normalizeSong({
    id: nextId("song"),
    title: "Untitled Song",
    artist: null,
    key: null,
    bpm: 120,
    timeSignature: "4/4",
    durationSeconds: 0,
    tempoMarkers: [],
    timeSignatureMarkers: [],
    regions: [],
    tracks: [],
    clips: [],
    sectionMarkers: [],
    projectRevision: state.projectRevision + 1,
  });
}

function buildInitialState(): DesktopApiMockState {
  const song = buildInitialSong();
  const waveforms: Record<string, WaveformSummaryDto> = {
    "audio/drums.wav": buildWaveformSummary("audio/drums.wav", 180),
    "audio/bass.wav": buildWaveformSummary("audio/bass.wav", 164),
    "audio/click.wav": buildWaveformSummary("audio/click.wav", 180),
    "audio/guide.wav": buildWaveformSummary("audio/guide.wav", 140),
  };
  const libraryAssets = sortLibraryAssets([
    {
      fileName: "drums.wav",
      filePath: "audio/drums.wav",
      durationSeconds: 180,
      isMissing: false,
      folderPath: null,
    },
    {
      fileName: "bass.wav",
      filePath: "audio/bass.wav",
      durationSeconds: 164,
      isMissing: false,
      folderPath: null,
    },
    {
      fileName: "click.wav",
      filePath: "audio/click.wav",
      durationSeconds: 180,
      isMissing: false,
      folderPath: null,
    },
    {
      fileName: "guide.wav",
      filePath: "audio/guide.wav",
      durationSeconds: 140,
      isMissing: false,
      folderPath: null,
    },
  ]);

  return {
    appSettings: {
      selectedOutputDevice: null,
      selectedAudioBackend: null,
      selectedOutputDeviceId: null,
      selectedOutputDeviceName: null,
      outputSampleRate: null,
      outputBufferSize: "default",
      outputChannelMapping: { channels: [0, 1] },
      outputSampleFormat: null,
      lowLatencyOutput: false,
      audioSingleThreadRender: false,
      selectedMidiDevice: null,
      selectedMidiOutputDevice: null,
      midiControllerOutput: null,
      midiStripsFollowSong: true,
      midiMarkerJumpsFollowSong: false,
      midiTakeoverMode: "valueScaling",
      suppressMissingMidiDeviceWarning: false,
      midiNetworkSession: false,
      midiVirtualPort: false,
      bluetoothMidiDevices: [],
      keepMidiInBackground: true,
      enabledOutputChannels: [0, 1],
      masterOutput: "auto",
      monitorOutput: "auto",
      locale: "en",
      metronomeEnabled: false,
      metronomeVolume: 0.8,
      metronomeOutput: "master",
      metronomeAccentEnabled: true,
      metronomeCompoundAccents: false,
      metronomeAccentPreset: 0,
      metronomeBeatPreset: 0,
      metronomeAccentPitch: 0,
      metronomeBeatPitch: 0,
      metronomeSubdivision: 1,
      metronomeSubdivisionPreset: 0,
      metronomeSubdivisionPitch: 0,
      metronomeSubdivisionGain: 0.5,
      voiceGuideEnabled: false,
      voiceGuideOutput: "monitor",
      voiceGuideVolume: 1.0,
      voiceGuideLeadBars: 1,
      voiceGuideCountInEnabled: true,
      voiceGuideCountStyle: "full",
      voiceGuideJumpsOnly: false,
      voiceGuideLanguage: "es",
      padEnabled: false,
      padId: "",
      padKey: 0,
      padVolume: 1.0,
      padOutput: "master",
      padFadeInSeconds: 0,
      padFadeOutSeconds: 0,
      padCrossfadeSeconds: 2,
      padFollowSongKey: false,
      padStopWithTransport: false,
      loopClockMode: "follow",
      loopFreeBpm: 0,
      loopQuantize: "bar",
      loopFollowTransport: true,
      loopOutput: "master",
      loopVolume: 1,
      oneShotOutput: "master",
      oneShotVolume: 1,
      activeLoopPatternId: "",
      activeOneShotBank: 0,
      globalJumpMode: "immediate",
      globalJumpBars: 4,
      songJumpTrigger: "immediate",
      songJumpBars: 4,
      songTransitionMode: "instant",
      fadeOutStopSeconds: 5,
      defaultCrossfadeSeconds: 0,
      crossfadeShortMode: "auto",
      fadeOutPause: true,
      // The jsdom suites exercise the classic library; the folder library has
      // its own tests.
      libraryMode: "classic",
      libraryPlaces: [],
      vampMode: "section",
      vampBars: 4,
      pauseAtSongEnd: false,
      vampBetweenSongs: false,
      trackMeterMode: "postFader",
      timelineNavigationScheme: "ableton",
      timelinePlayheadFollowMode: "ahead",
      importMergeMatchingTracks: true,
      songTrackLayout: "shared",
      defaultSongTemplate: null,
      autoColorNewTracks: true,
      prerenderedPitch: false,
      prerenderedPitchBridge: true,
      sessionStorageVolume: null,
      referenceImportedAudio: true,
      // Off in the mock: tests drive saving explicitly and must not race a
      // background autosave timer.
      autoSaveEnabled: false,
      autoSaveIntervalMinutes: 5,
      midiMappings: {},
    },
    audioOutputDevices: {
      devices: ["Mock Built-in Output"],
      defaultDevice: "Mock Built-in Output",
      channelCounts: { "Mock Built-in Output": 8 },
      backends: ["wasapi"],
      deviceDescriptors: [
        {
          backend: "wasapi",
          backendId: "WASAPI",
          stableId: "WASAPI::Mock Built-in Output",
          name: "Mock Built-in Output",
          displayName: "WASAPI: Mock Built-in Output",
          isDefault: true,
          maxOutputChannels: 8,
          defaultSampleRate: 48000,
          supportedSampleRates: [44100, 48000],
          supportedBufferSizes: [128, 256, 512],
          supportedSampleFormats: ["f32"],
        },
      ],
    },
    midiInputs: ["Mock MIDI Pedal"],
    libraryAssets,
    libraryFolders: [],
    activeVamp: null,
    pendingMarkerJump: null,
    pendingAutomationCue: null,
    activeMixSceneIds: [],
    playbackPositionSeconds: 0,
    playbackState: "stopped",
    projectRevision: 1,
    song,
    songDir: MOCK_SONG_DIR,
    songFilePath: MOCK_SONG_FILE_PATH,
    waveforms,
  };
}

function buildSongTempoRegions(
  song: SongView | null | undefined,
): Array<SongRegionSummary & TimelineRegion> {
  if (!song) {
    return [];
  }

  const markers = [
    ...song.tempoMarkers
      .filter((marker) => marker.startSeconds > 0)
      .map((marker) => ({
        startSeconds: marker.startSeconds,
        bpm: marker.bpm,
        timeSignature: null as string | null,
      })),
    ...song.timeSignatureMarkers
      .filter((marker) => marker.startSeconds > 0)
      .map((marker) => ({
        startSeconds: marker.startSeconds,
        bpm: null as number | null,
        timeSignature: marker.signature,
      })),
  ].sort((left, right) => left.startSeconds - right.startSeconds);
  const regions: Array<SongRegionSummary & TimelineRegion> = [];
  let startSeconds = 0;
  let bpm = song.bpm;
  let timeSignature = song.timeSignature;

  for (const marker of markers) {
    if (marker.startSeconds <= startSeconds) {
      bpm = marker.bpm ?? bpm;
      timeSignature = marker.timeSignature ?? timeSignature;
      continue;
    }

    regions.push({
      id: `tempo-region-${startSeconds.toFixed(4)}`,
      name: `Tempo ${bpm.toFixed(2)}`,
      startSeconds,
      endSeconds: marker.startSeconds,
      transposeSemitones: 0,
      key: null,
      warpEnabled: false,
      warpSourceBpm: null,
      master: { gain: 1.0 },
      compactColumnWidthRem: null,
      bpm,
      timeSignature,
    });
    startSeconds = marker.startSeconds;
    bpm = marker.bpm ?? bpm;
    timeSignature = marker.timeSignature ?? timeSignature;
  }

  regions.push({
    id: `tempo-region-${startSeconds.toFixed(4)}-tail`,
    name: `Tempo ${bpm.toFixed(2)}`,
    startSeconds,
    endSeconds: Math.max(startSeconds, SONG_TEMPO_REGION_VISUAL_END_SECONDS),
    transposeSemitones: 0,
    key: null,
    warpEnabled: false,
    warpSourceBpm: null,
    master: { gain: 1.0 },
    compactColumnWidthRem: null,
    bpm,
    timeSignature,
  });

  return regions;
}

function normalizeSong(song: SongView): SongView {
  const tracks = song.tracks.map((track) => ({
    ...track,
    parentTrackId: track.parentTrackId ?? null,
    audioTo: track.audioTo ?? "master",
  }));
  const trackIndex = new Map(tracks.map((track) => [track.id, track]));
  const normalizedTracks = tracks.map((track) => {
    let depth = 0;
    let cursor = track.parentTrackId;

    while (cursor) {
      depth += 1;
      cursor = trackIndex.get(cursor)?.parentTrackId ?? null;
    }

    return {
      ...track,
      depth,
      hasChildren: tracks.some(
        (candidate) => candidate.parentTrackId === track.id,
      ),
    };
  });

  const normalizedClips = song.clips.map((clip) => ({
    ...clip,
    isMissing: clip.isMissing ?? false,
    trackName: trackIndex.get(clip.trackId)?.name ?? clip.trackName,
  }));

  const durationSeconds = Math.max(
    song.durationSeconds,
    normalizedClips.reduce(
      (maxDuration, clip) =>
        Math.max(maxDuration, clip.timelineStartSeconds + clip.durationSeconds),
      0,
    ),
    song.regions.reduce(
      (maxDuration, region) => Math.max(maxDuration, region.endSeconds),
      0,
    ),
  );

  return {
    ...song,
    durationSeconds,
    tracks: normalizedTracks,
    clips: normalizedClips,
    regions: [...song.regions].sort(
      (left, right) => left.startSeconds - right.startSeconds,
    ),
    sectionMarkers: [...song.sectionMarkers].sort(
      (left, right) => left.startSeconds - right.startSeconds,
    ),
    tempoMarkers: [...song.tempoMarkers].sort(
      (left, right) => left.startSeconds - right.startSeconds,
    ),
    timeSignatureMarkers: [...song.timeSignatureMarkers].sort(
      (left, right) => left.startSeconds - right.startSeconds,
    ),
    automationCues: [...(song.automationCues ?? [])].sort(
      (left, right) => left.atSeconds - right.atSeconds,
    ),
    mixScenes: [...(song.mixScenes ?? [])],
    automationTrack: song.automationTrack ?? null,
  };
}

function buildSnapshot(): TransportSnapshot {
  const currentMarker =
    [...state.song.sectionMarkers]
      .reverse()
      .find((marker) => state.playbackPositionSeconds >= marker.startSeconds) ??
    null;
  const musicalPosition = getCumulativeMusicalPosition(
    state.playbackPositionSeconds,
    buildSongTempoRegions(state.song),
    state.song.bpm,
    state.song.timeSignature,
  );

  return {
    playbackState: state.playbackState,
    positionSeconds: state.playbackPositionSeconds,
    currentMarker,
    pendingMarkerJump: state.pendingMarkerJump
      ? clone(state.pendingMarkerJump)
      : null,
    pendingAutomationCue: state.pendingAutomationCue
      ? clone(state.pendingAutomationCue)
      : null,
    activeVamp: state.activeVamp ? clone(state.activeVamp) : null,
    automationCues: clone(state.song.automationCues ?? []),
    mixScenes: clone(state.song.mixScenes ?? []),
    activeMixSceneIds: [...state.activeMixSceneIds],
    musicalPosition,
    transportClock: {
      anchorPositionSeconds: state.playbackPositionSeconds,
      running: state.playbackState === "playing",
      lastSeekPositionSeconds: state.playbackPositionSeconds,
      lastStartPositionSeconds:
        state.playbackState === "playing"
          ? state.playbackPositionSeconds
          : null,
      lastJumpPositionSeconds: null,
    },
    projectRevision: state.projectRevision,
    songDir: state.songDir,
    songFilePath: state.songFilePath,
    isNativeRuntime: true,
  };
}

function replaceSong(nextSong: SongView) {
  state.song = normalizeSong({
    ...nextSong,
    projectRevision: nextRevision(),
  });
}

function getTrack(trackId: string) {
  return state.song.tracks.find((track) => track.id === trackId) ?? null;
}

function getTrackInsertIndex(
  insertAfterTrackId: string | null,
  parentTrackId: string | null,
) {
  const tracks = state.song.tracks;
  if (insertAfterTrackId) {
    const anchorIndex = tracks.findIndex(
      (track) => track.id === insertAfterTrackId,
    );
    if (anchorIndex >= 0) {
      const anchorDepth = tracks[anchorIndex]?.depth ?? 0;
      let end = anchorIndex + 1;
      while ((tracks[end]?.depth ?? -1) > anchorDepth) {
        end += 1;
      }
      return end;
    }
  }

  if (parentTrackId) {
    const parentIndex = tracks.findIndex((track) => track.id === parentTrackId);
    if (parentIndex >= 0) {
      let end = parentIndex + 1;
      while ((tracks[end]?.depth ?? -1) > (tracks[parentIndex]?.depth ?? 0)) {
        end += 1;
      }
      return end;
    }
  }

  return tracks.length;
}

function ensureWaveform(filePath: string, durationSeconds: number) {
  if (!state.waveforms[filePath]) {
    state.waveforms[filePath] = buildWaveformSummary(filePath, durationSeconds);
  }
}

function findLibraryAsset(filePath: string) {
  return (
    state.libraryAssets.find((asset) => asset.filePath === filePath) ?? null
  );
}

function createPendingJump(
  marker: Pick<SectionMarkerSummary, "id" | "name" | "startSeconds"> & {
    digit?: number | null;
  },
  trigger: JumpTriggerLabel,
  transition: PendingJumpSummary["transition"] = "instant",
): PendingJumpSummary {
  return {
    targetMarkerId: marker.id,
    targetMarkerName: marker.name,
    targetDigit: marker.digit ?? null,
    trigger,
    executeAtSeconds:
      trigger === "immediate"
        ? marker.startSeconds
        : Math.max(state.playbackPositionSeconds, marker.startSeconds),
    targetSeconds: marker.startSeconds,
    transition,
  };
}

function createRegionFromSelection(
  startSeconds: number,
  endSeconds: number,
): SongRegionSummary {
  return {
    id: nextId("region"),
    name: state.song.title,
    startSeconds: Math.max(0, startSeconds),
    endSeconds: Math.max(startSeconds, endSeconds),
    transposeSemitones: 0,
    key: null,
    warpEnabled: false,
    warpSourceBpm: null,
    master: { gain: 1.0 },
    compactColumnWidthRem: null,
  };
}

/**
 * Give a region of the mock song a captured original / arrangements, as the
 * backend's `SongRegionSummary.structure` would carry it.
 */
export function setRegionStructureForTest(
  regionId: string,
  structure: SongStructureSummary | undefined,
) {
  replaceSong({
    ...state.song,
    regions: state.song.regions.map((region) =>
      region.id === regionId ? { ...region, structure } : region,
    ),
  });
}

function updateRegionStructure(
  regionId: string,
  update: (structure: SongStructureSummary | undefined) => SongStructureSummary | undefined,
) {
  replaceSong({
    ...state.song,
    regions: state.song.regions.map((region) =>
      region.id === regionId
        ? { ...region, structure: update(region.structure) }
        : region,
    ),
  });
  return { snapshot: clone(buildSnapshot()), warnings: [], droppedBlocks: [] };
}

/** Sections of a region from its markers, the way the backend derives them
 * (simplified: every marker inside the region opens a section). */
function mockSectionsFor(regionId: string): SongStructureSummary["sections"] {
  const region = state.song.regions.find((candidate) => candidate.id === regionId);
  if (!region) return [];
  const markers = state.song.sectionMarkers
    .filter(
      (marker) =>
        marker.startSeconds >= region.startSeconds &&
        marker.startSeconds < region.endSeconds,
    )
    .sort((left, right) => left.startSeconds - right.startSeconds);
  return markers.map((marker, index) => {
    const end = markers[index + 1]?.startSeconds ?? region.endSeconds;
    return {
      markerId: marker.id,
      name: marker.name,
      kind: marker.kind ?? "custom",
      variant: marker.variant ?? null,
      color: marker.color ?? null,
      implicit: false,
      startSeconds: marker.startSeconds,
      endSeconds: end,
      bars: (end - marker.startSeconds) / 2,
    };
  });
}

// ── Loops de batería y one shots (plan drum-loops) ──────────────────────────
let rhythmLibrary: RhythmLibrary = { kits: [], patterns: [], oneShots: { banks: [] } };
let rhythmSamples: RhythmSampleEntry[] = [];
let importUserSampleError: string | null = null;

let rhythmPacks: RhythmPacksCatalog = { packs: [], offline: false };
const rhythmPackListeners = new Set<(progress: RhythmPackProgress) => void>();

export function setRhythmPacksForTest(catalog: RhythmPacksCatalog) {
  rhythmPacks = clone(catalog);
}

export function emitRhythmPackProgressForTest(progress: RhythmPackProgress) {
  for (const listener of rhythmPackListeners) listener(progress);
}

export function setRhythmSamplesForTest(samples: RhythmSampleEntry[]) {
  rhythmSamples = clone(samples);
}

export function failNextImportForTest(message: string | null) {
  importUserSampleError = message;
}
const rhythmMeterListeners = new Set<(payload: RhythmMeterPayload) => void>();
/** Llamadas del camino rápido, para que los tests de la UI comprueben qué se
 * mandó sin espiar cada función. */
export const rhythmTriggerCallsForTest: Array<{ command: string; args: Record<string, unknown> }> = [];

export function setRhythmLibraryForTest(library: RhythmLibrary) {
  rhythmLibrary = clone(library);
}

export function emitRhythmMetersForTest(payload: RhythmMeterPayload) {
  for (const listener of rhythmMeterListeners) listener(payload);
}

function recordRhythmTrigger(command: string, args: Record<string, unknown> = {}) {
  rhythmTriggerCallsForTest.push({ command, args });
  return true;
}

function upsertById<T extends { id: string }>(list: T[], item: T): T[] {
  const index = list.findIndex((entry) => entry.id === item.id);
  if (index < 0) return [...list, clone(item)];
  const next = list.slice();
  next[index] = clone(item);
  return next;
}

export function resetTestDesktopApiMock() {
  rhythmLibrary = { kits: [], patterns: [], oneShots: { banks: [] } };
  rhythmSamples = [];
  importUserSampleError = null;
  rhythmPacks = { packs: [], offline: false };
  rhythmPackListeners.clear();
  rhythmMeterListeners.clear();
  rhythmTriggerCallsForTest.length = 0;
  idCounter = 0;
  state = buildInitialState();
  waveformReadyListeners = [];
  waveformProgressListeners = [];
}

/**
 * Leave the mock on a brand-new song: no regions, no section markers, no
 * tracks — the state the app is in right after "New song". Used by regression
 * tests for features that must stay reachable before the user has laid down
 * any material.
 */
export function useEmptySongForTest() {
  replaceSong(buildEmptySong());
  state.libraryAssets = [];
  state.libraryFolders = [];
  state.playbackPositionSeconds = 0;
  state.playbackState = "stopped";
}

/**
 * Replace the song's tracks with `count` plain audio tracks named
 * "Track 1".."Track N" and no clips: a session as big as the 138-track one
 * from docs/plans/completed/track-virtualization, for the row-window tests.
 */
export function useManyTracksSongForTest(
  count: number,
  /** Per-track overrides: own heights, folders, collapsed folders. */
  overrides: (index: number) => Partial<SongView["tracks"][number]> = () => ({}),
) {
  replaceSong({
    ...state.song,
    tracks: Array.from({ length: count }, (_, index) => ({
      id: `many-track-${index}`,
      name: `Track ${index + 1}`,
      kind: "audio" as const,
      parentTrackId: null,
      depth: 0,
      hasChildren: false,
      volume: 1,
      pan: 0,
      muted: false,
      solo: false,
      audioTo: "master",
      transposeEnabled: false,
      ...overrides(index),
    })),
    clips: [],
  });
}

export function emitWaveformReadyForTest(
  filePath: string,
  durationSeconds: number,
) {
  const summary = buildWaveformSummary(filePath, durationSeconds);
  state.waveforms[filePath] = summary;
  const event: WaveformReadyEvent = {
    songDir: state.songDir,
    waveformKey: filePath,
    summary: clone(summary),
  };

  for (const listener of waveformReadyListeners) {
    listener(clone(event));
  }
}

/**
 * Push a PARTIAL waveform, as the backend does every ~150 ms while a file is
 * still being analysed: real peaks up to `analyzedSeconds`, silence after it.
 * Unlike `emitWaveformReadyForTest` this does NOT settle the mock's stored
 * waveform — more progress (and finally a ready event) is still expected.
 */
export function emitWaveformProgressForTest(
  filePath: string,
  durationSeconds: number,
  analyzedSeconds: number,
) {
  const summary = {
    ...buildWaveformSummary(filePath, durationSeconds),
    analyzedSeconds,
  };
  const event: WaveformProgressEvent = {
    songDir: state.songDir,
    waveformKey: filePath,
    analyzedSeconds,
    durationSeconds,
    summary: clone(summary),
  };

  for (const listener of waveformProgressListeners) {
    listener(clone(event));
  }
}

/**
 * Switch the mock's active song to a DIFFERENT one within the same session
 * (same songDir, new song id/clips/waveformKeys) and bump the project
 * revision, mirroring what the real backend does when the user opens
 * another song in the project. Distinct from `replaceSong`, which mutates
 * the current song in place and keeps its id — this is for regression tests
 * around cross-song state (e.g. the waveform-cache bug where a new song
 * inherited the previous song's waveforms).
 */
export function switchToDifferentSongForTest(
  waveformKey: string,
  durationSeconds: number,
) {
  const song = nextId("song");
  const track = {
    id: nextId("track"),
    name: "Track",
    kind: "audio" as const,
    parentTrackId: null,
    depth: 0,
    hasChildren: false,
    volume: 1,
    pan: 0,
    muted: false,
    solo: false,
    audioTo: "master",
    transposeEnabled: false,
  };
  const clip = {
    id: nextId("clip"),
    trackId: track.id,
    trackName: track.name,
    filePath: waveformKey,
    waveformKey,
    isMissing: false,
    timelineStartSeconds: 0,
    sourceStartSeconds: 0,
    sourceWindowDurationSeconds: durationSeconds,
    sourceDurationSeconds: durationSeconds,
    durationSeconds,
    gain: 1,
  };
  state.waveforms[waveformKey] = buildWaveformSummary(
    waveformKey,
    durationSeconds,
  );
  state.song = normalizeSong({
    id: song,
    title: "Other Song",
    artist: null,
    key: null,
    bpm: 120,
    timeSignature: "4/4",
    durationSeconds,
    tempoMarkers: [],
    timeSignatureMarkers: [],
    regions: [],
    tracks: [track],
    clips: [clip],
    sectionMarkers: [],
    projectRevision: nextRevision(),
  });
}

export const testDesktopApiMock = {
  listenToRhythmMeters: async (handler: (payload: RhythmMeterPayload) => void) => {
    rhythmMeterListeners.add(handler);
    return () => {
      rhythmMeterListeners.delete(handler);
    };
  },
  getRhythmLibrary: async () => clone(rhythmLibrary),
  getRhythmState: async (): Promise<RhythmMeterPayload> => ({
    loopStep: -1,
    loopBar: 0,
    loopPlaying: false,
    loopRows: [],
    oneShotsActive: 0,
  }),
  saveLoopPattern: async (pattern: LoopPattern) => {
    rhythmLibrary = { ...rhythmLibrary, patterns: upsertById(rhythmLibrary.patterns, pattern) };
    return clone(rhythmLibrary);
  },
  deleteLoopPattern: async (patternId: string) => {
    rhythmLibrary = { ...rhythmLibrary, patterns: rhythmLibrary.patterns.filter((p) => p.id !== patternId) };
    return clone(rhythmLibrary);
  },
  saveDrumKit: async (kit: DrumKit) => {
    rhythmLibrary = { ...rhythmLibrary, kits: upsertById(rhythmLibrary.kits, kit) };
    return clone(rhythmLibrary);
  },
  deleteDrumKit: async (kitId: string) => {
    rhythmLibrary = { ...rhythmLibrary, kits: rhythmLibrary.kits.filter((k) => k.id !== kitId) };
    return clone(rhythmLibrary);
  },
  saveOneShotSet: async (set: OneShotSet) => {
    rhythmLibrary = { ...rhythmLibrary, oneShots: clone(set) };
    return clone(rhythmLibrary);
  },
  assignLoopToSong: async (regionId: string, pattern: LoopPattern) => {
    const region = state.song.regions.find((r) => r.id === regionId);
    if (region) {
      region.loop = { pattern: clone(pattern), autostart: true, initialRows: [] };
      state.projectRevision += 1;
    }
    return clone(buildSnapshot());
  },
  previewLoopPattern: async (pattern: LoopPattern | null) => {
    recordRhythmTrigger("preview_loop_pattern", { patternId: pattern?.id ?? null });
  },
  clearSongLoop: async (regionId: string) => {
    const region = state.song.regions.find((r) => r.id === regionId);
    if (region) {
      region.loop = null;
      state.projectRevision += 1;
    }
    return clone(buildSnapshot());
  },
  loopToggle: async () => recordRhythmTrigger("loop_toggle"),
  loopToggleRow: async (row: number) => recordRhythmTrigger("loop_toggle_row", { row }),
  setLoopPlaying: async (playing: boolean) => {
    recordRhythmTrigger("set_loop_playing", { playing });
  },
  loopSetRow: async (row: number, variation: number) => recordRhythmTrigger("loop_set_row", { row, variation }),
  loopSetAllRows: async (variation: number) => recordRhythmTrigger("loop_set_all_rows", { variation }),
  oneShotDown: async (pad: number, velocity?: number) =>
    recordRhythmTrigger("one_shot_down", { pad, velocity: velocity ?? null }),
  oneShotUp: async (pad: number) => recordRhythmTrigger("one_shot_up", { pad }),
  oneShotsStopAll: async () => recordRhythmTrigger("one_shots_stop_all"),
  setLoopConfig: async (config: {
    clockMode: AppSettings["loopClockMode"];
    freeBpm: number;
    quantize: AppSettings["loopQuantize"];
    output: string;
    volume: number;
    followTransport?: boolean;
  }) => {
    state.appSettings = {
      ...state.appSettings,
      loopFollowTransport: config.followTransport ?? state.appSettings.loopFollowTransport,
      loopClockMode: config.clockMode,
      loopFreeBpm: config.freeBpm,
      loopQuantize: config.quantize,
      loopOutput: config.output,
      loopVolume: config.volume,
    };
    return clone(state.appSettings);
  },
  setOneShotConfig: async (output: string, volume: number) => {
    state.appSettings = { ...state.appSettings, oneShotOutput: output, oneShotVolume: volume };
    return clone(state.appSettings);
  },
  setActivePattern: async (patternId: string) => {
    state.appSettings = { ...state.appSettings, activeLoopPatternId: patternId };
    return clone(state.appSettings);
  },
  setOneShotBank: async (bank: number) => {
    state.appSettings = { ...state.appSettings, activeOneShotBank: bank };
    return clone(state.appSettings);
  },
  listRhythmSamples: async () => clone(rhythmSamples),
  getRhythmPacksCatalog: async () => clone(rhythmPacks),
  downloadRhythmPack: async (packId: string) => {
    rhythmPacks = {
      ...rhythmPacks,
      packs: rhythmPacks.packs.map((p) => (p.id === packId ? { ...p, installed: true } : p)),
    };
    return clone(rhythmLibrary);
  },
  deleteRhythmPack: async (packId: string) => {
    rhythmPacks = {
      ...rhythmPacks,
      packs: rhythmPacks.packs.map((p) => (p.id === packId ? { ...p, installed: false } : p)),
    };
    return clone(rhythmLibrary);
  },
  listenToRhythmPackProgress: async (handler: (progress: RhythmPackProgress) => void) => {
    rhythmPackListeners.add(handler);
    return () => {
      rhythmPackListeners.delete(handler);
    };
  },
  importUserSample: async (path: string, _kind: UserSampleKind): Promise<DrumSampleRef> => {
    if (importUserSampleError) throw new Error(importUserSampleError);
    const file = path.split(/[\\/]/).pop() ?? "sample.wav";
    rhythmSamples = [...rhythmSamples, { sample: { source: { kind: "user" }, file }, name: file.replace(/\.[^.]+$/, ""), bytes: 1 }];
    return { source: { kind: "user" }, file };
  },
  listenToTransportLifecycle:
    async (_handler: (event: TransportLifecycleEvent) => void) => () => {},
  listenToAudioMeters:
    async (_handler: (levels: AudioMeterLevel[]) => void) => () => {},
  listenToRegionMeters:
    async (_handler: (levels: RegionMeterLevel[]) => void) => () => {},
  listenToAudioDeviceStatus:
    async (_handler: (status: AudioDeviceStatusEvent) => void) => () => {},
  listenToLibraryImportProgress:
    async (_handler: (event: LibraryImportProgressEvent) => void) => () => {},
  listenToProjectLoadProgress:
    async (_handler: (event: ProjectLoadProgressEvent) => void) => () => {},
  listenToWaveformReady: async (
    handler: (event: WaveformReadyEvent) => void,
  ) => {
    waveformReadyListeners.push(handler);
    return () => {
      waveformReadyListeners = waveformReadyListeners.filter(
        (listener) => listener !== handler,
      );
    };
  },
  listenToWaveformProgress: async (
    handler: (event: WaveformProgressEvent) => void,
  ) => {
    waveformProgressListeners.push(handler);
    return () => {
      waveformProgressListeners = waveformProgressListeners.filter(
        (listener) => listener !== handler,
      );
    };
  },
  listenToSettingsUpdated:
    async (_handler: (settings: AppSettings) => void) => () => {},
  // "Abrir con" del sistema: en los tests la app nunca arranca con un fichero,
  // así que el hueco está siempre vacío y nadie emite el evento.
  listenToOpenWithFile: async (_handler: (file: OpenWithFile) => void) => () => {},
  takePendingOpenWithFile: async (): Promise<OpenWithFile | null> => null,
  // "Reanudar" tras un reposo largo: en los tests el audio nunca se duerme.
  // Sin esto el AudioIdleWakePrompt llamaba al listen real de Tauri y dejaba
  // decenas de promesas rechazadas sin manejar, que hacían fallar la suite.
  listenToAudioIdleWake: async (_handler: () => void) => () => {},
  takeAudioIdleWake: async (): Promise<boolean> => false,
  listenToMidiRawMessage:
    async (
      _handler: (message: {
        status: number;
        data1: number;
        data2: number;
      }) => void,
    ) =>
    () => {},
  getTransportSnapshot: async () => clone(buildSnapshot()),
  // Mirrors the real contract: the UI never takes peaks inline, they come
  // through getWaveformSummaries (useSongWaveforms).
  getSongView: async () => {
    const { waveforms: _omitted, ...rest } = state.song;
    return clone(rest as SongView);
  },
  getWaveformSummaries: async (waveformKeys: string[]) =>
    waveformKeys
      .map((waveformKey) => state.waveforms[waveformKey])
      .filter(Boolean)
      .map((entry) => clone(entry)),
  getLibraryWaveformSummaries: async (filePaths: string[]) =>
    filePaths
      .map((filePath) => state.waveforms[filePath])
      .filter(Boolean)
      .map((entry) => clone(entry)),
  getLibraryAssets: async () => clone(sortLibraryAssets(state.libraryAssets)),
  getLibraryFolders: async () => clone(state.libraryFolders),
  getDesktopPerformanceSnapshot: async () => ({
    copyMillis: 0,
    wavAnalysisMillis: 0,
    waveformWriteMillis: 0,
    songSaveMillis: 0,
    transportSnapshotBuildMillis: 0,
    songViewBuildMillis: 0,
    waveformCacheHits: 0,
    waveformCacheMisses: 0,
    transportSnapshotBytes: 0,
    songViewBytes: 0,
    lastReactRenderMillis: 0,
    projectRevision: state.projectRevision,
    cachedWaveforms: Object.keys(state.waveforms).length,
  }),
  getSettings: async () => clone(state.appSettings),
  saveSettings: async (settings: AppSettings) => {
    state.appSettings = clone(settings);
    return clone(state.appSettings);
  },
  updateAudioSettings: async (settings: AppSettings) => {
    state.appSettings = clone(settings);
    return clone(state.appSettings);
  },
  getAudioOutputDevices: async () => clone(state.audioOutputDevices),
  getMidiInputs: async () => clone(state.midiInputs),
  reportUiRenderMetric: async (_renderMillis: number) => {},
  createSong: async () => {
    replaceSong(buildEmptySong());
    state.libraryAssets = [];
    state.libraryFolders = [];
    state.pendingMarkerJump = null;
    state.pendingAutomationCue = null;
    state.playbackPositionSeconds = 0;
    state.playbackState = "stopped";
    return clone(buildSnapshot());
  },
  saveProject: async () => clone(buildSnapshot()),
  saveProjectAs: async () => clone(buildSnapshot()),
  listSessionTemplates: async () => [],
  saveSessionAsTemplate: async () => false,
  pickAndImportSessionTemplate: async () => null,
  importSessionTemplateFrom: async (sourcePath: string, nameHint?: string | null) => ({
    name: nameHint ?? sourcePath.split(/[\\/]/).pop()?.replace(/\.lttemplate$/i, "") ?? "Plantilla",
    path: sourcePath,
  }),
  createSongFromTemplateFile: async () => clone(buildSnapshot()),
  createSongFromTemplatePath: async (_templatePath: string) =>
    clone(buildSnapshot()),
  undoAction: async () => clone(buildSnapshot()),
  redoAction: async () => clone(buildSnapshot()),
  updateSongTempo: async (bpm: number) => {
    replaceSong({
      ...state.song,
      bpm,
    });
    return clone(buildSnapshot());
  },
  updateSongRegionKey: async (regionId: string, key: string | null) => {
    const trimmed = key?.trim();
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) =>
        region.id === regionId
          ? { ...region, key: trimmed && trimmed.length > 0 ? trimmed : null }
          : region,
      ),
    });
    return clone(buildSnapshot());
  },
  setSongRegionKeyChanges: async (
    regionId: string,
    changes: { id?: string | null; startSeconds: number; key: string }[],
  ) => {
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) =>
        region.id === regionId
          ? {
              ...region,
              keyChanges: changes
                .filter(
                  (change) =>
                    change.startSeconds > region.startSeconds &&
                    change.startSeconds < region.endSeconds,
                )
                .sort((left, right) => left.startSeconds - right.startSeconds)
                .map((change) => ({
                  id: change.id ?? nextId("key-change"),
                  startSeconds: change.startSeconds,
                  key: change.key,
                })),
            }
          : region,
      ),
    });
    return clone(buildSnapshot());
  },
  upsertSongTempoMarker: async (args: {
    markerId?: string | null;
    startSeconds: number;
    bpm: number;
  }) => {
    const nextMarkers = state.song.tempoMarkers.filter(
      (marker) => marker.id !== args.markerId,
    );
    nextMarkers.push({
      id: args.markerId ?? nextId("tempo-marker"),
      startSeconds: Math.max(0, args.startSeconds),
      bpm: args.bpm,
    });
    replaceSong({
      ...state.song,
      tempoMarkers: nextMarkers,
    });
    return clone(buildSnapshot());
  },
  applySongChangesAt: async () => clone(buildSnapshot()),
  getSongSectionsPreview: async () => [] as import("@libretracks/shared/models").StructureSectionSummary[],
  createMedley: async () => clone(buildSnapshot()),
  setSongClickTempoAt: async () => clone(buildSnapshot()),
  listUnusedLibraryAssets: async () => [] as Array<{ filePath: string; sizeBytes: number }>,
  deleteUnusedLibraryAssets: async () => ({ deleted: 0, freedBytes: 0 }),
  setSongsMedley: async () => clone(buildSnapshot()),
  setSongRegionInfo: async () => clone(buildSnapshot()),
  deleteSongPitchChange: async () => clone(buildSnapshot()),
  updateSongPitchChange: async () => clone(buildSnapshot()),
  listCustomVoiceCues: async () => [] as Array<{ name: string; label: string }>,
  openCustomCuesFolder: async () => "/tmp/custom-cues",
  importCustomVoiceCues: async () => undefined,
  deleteCustomVoiceCue: async () => undefined,
  renameCustomVoiceCue: async () => undefined,
  previewCustomVoiceCue: async () => 1,
  insertSongSpeedPoint: async (startSeconds: number, bpm?: number) => {
    // Simplificado: un punto de velocidad nuevo con el tempo pedido.
    replaceSong({
      ...state.song,
      tempoMarkers: [
        ...state.song.tempoMarkers,
        {
          id: nextId("tempo-marker"),
          startSeconds: Math.max(0, startSeconds),
          bpm: bpm ?? state.song.bpm,
          sourceBpm: state.song.bpm,
        },
      ].sort((left, right) => left.startSeconds - right.startSeconds),
    });
    return clone(buildSnapshot());
  },
  setSongSpeedBpm: async (point: { markerId?: string; regionId?: string }, bpm: number) => {
    replaceSong({
      ...state.song,
      bpm: point.regionId ? bpm : state.song.bpm,
      tempoMarkers: state.song.tempoMarkers.map((marker) =>
        marker.id === point.markerId ? { ...marker, bpm } : marker,
      ),
    });
    return clone(buildSnapshot());
  },
  setSongSpeedRamp: async (point: { markerId?: string; regionId?: string }, ramp: boolean) => {
    // Como el backend: el arranque de una canción sin marca gana una.
    const region = point.regionId ? state.song.regions.find((item) => item.id === point.regionId) : undefined;
    const startMarker = region
      ? state.song.tempoMarkers.find((marker) => Math.abs(marker.startSeconds - region.startSeconds) < 1e-3)
      : undefined;
    const targetId = point.markerId ?? startMarker?.id;
    const tempoMarkers = state.song.tempoMarkers.map((marker) =>
      marker.id === targetId ? { ...marker, ramp } : marker,
    );
    if (region && !startMarker && ramp) {
      tempoMarkers.push({
        id: `tempo-start-${region.id}`,
        startSeconds: region.startSeconds,
        bpm: getEffectiveBpmAt(state.song, region.startSeconds),
        ramp: true,
      });
      tempoMarkers.sort((left, right) => left.startSeconds - right.startSeconds);
    }
    replaceSong({ ...state.song, tempoMarkers });
    return clone(buildSnapshot());
  },
  setSongTempoMarkerSpeed: async (markerId: string, changesSpeed: boolean) => {
    replaceSong({
      ...state.song,
      tempoMarkers: state.song.tempoMarkers.map((marker) =>
        marker.id === markerId
          ? { ...marker, sourceBpm: changesSpeed ? marker.bpm : undefined }
          : marker,
      ),
    });
    return clone(buildSnapshot());
  },
  moveSongSpeedPoint: async (markerId: string, startSeconds: number) => {
    replaceSong({
      ...state.song,
      tempoMarkers: state.song.tempoMarkers
        .map((marker) => (marker.id === markerId ? { ...marker, startSeconds } : marker))
        .sort((left, right) => left.startSeconds - right.startSeconds),
    });
    return clone(buildSnapshot());
  },
  setSongTempoMarkerRamp: async (markerId: string, ramp: boolean) => {
    replaceSong({
      ...state.song,
      tempoMarkers: state.song.tempoMarkers.map((marker) =>
        marker.id === markerId ? { ...marker, ramp } : marker,
      ),
    });
    return clone(buildSnapshot());
  },
  deleteSongTempoMarker: async (markerId: string) => {
    replaceSong({
      ...state.song,
      tempoMarkers: state.song.tempoMarkers.filter(
        (marker) => marker.id !== markerId,
      ),
    });
    return clone(buildSnapshot());
  },
  updateSongTimeSignature: async (signature: string) => {
    replaceSong({
      ...state.song,
      timeSignature: signature,
      timeSignatureMarkers: [],
    });
    return clone(buildSnapshot());
  },
  upsertSongTimeSignatureMarker: async (
    startSeconds: number,
    signature: string,
  ) => {
    const nextMarkers = state.song.timeSignatureMarkers.filter(
      (marker) => Math.abs(marker.startSeconds - startSeconds) > 0.0001,
    );
    nextMarkers.push({
      id: nextId("time-signature-marker"),
      startSeconds: Math.max(0, startSeconds),
      signature,
    });
    replaceSong({
      ...state.song,
      timeSignatureMarkers: nextMarkers,
    });
    return clone(buildSnapshot());
  },
  deleteSongTimeSignatureMarker: async (markerId: string) => {
    replaceSong({
      ...state.song,
      timeSignatureMarkers: state.song.timeSignatureMarkers.filter(
        (marker) => marker.id !== markerId,
      ),
    });
    return clone(buildSnapshot());
  },
  openProject: async () => {
    resetTestDesktopApiMock();
    return clone(buildSnapshot());
  },
  pickAndImportSong: async () => clone(buildSnapshot()),
  pickAndImportExternalProject: async () =>
    clone({
      snapshot: buildSnapshot(),
      libraryAssets: state.libraryAssets,
    } satisfies SongPackageImportResponse),
  pickExternalProjectPath: async () => null,
  pickAndImportExternalProjectIntoSession: async () =>
    clone({
      snapshot: buildSnapshot(),
      libraryAssets: state.libraryAssets,
    } satisfies SongPackageImportResponse),
  importLibraryAssetsFromDialog: async () => clone(state.libraryAssets),
  importAudioFilesFromPaths: async (
    files: Array<{ fileName: string; sourcePath: string }>,
  ) => {
    const importedAssets = files.map((file, index) => {
      const normalizedName = file.fileName.replace(/^.*[\\/]/, "");
      const filePath = `audio/${normalizedName}`;
      const durationSeconds = 45 + index * 15;
      return {
        fileName: normalizedName,
        filePath,
        durationSeconds,
        isMissing: false,
        folderPath: null,
      } satisfies LibraryAssetSummary;
    });

    for (const asset of importedAssets) {
      if (
        !state.libraryAssets.some(
          (existing) => existing.filePath === asset.filePath,
        )
      ) {
        state.libraryAssets.push(asset);
      }
      delete state.waveforms[asset.filePath];
    }

    state.libraryAssets = sortLibraryAssets(state.libraryAssets);
    return clone({ assets: importedAssets, skipped: [] });
  },
  importAudioFilesFromBytes: async (
    files: Array<{ fileName: string; bytes: Uint8Array | number[] }>,
  ) => {
    const importedAssets = files.map((file, index) => {
      const normalizedName = file.fileName.replace(/^.*[\\/]/, "");
      const filePath = `audio/${normalizedName}`;
      const durationSeconds = 45 + index * 15;
      return {
        fileName: normalizedName,
        filePath,
        durationSeconds,
        isMissing: false,
        folderPath: null,
      } satisfies LibraryAssetSummary;
    });

    for (const asset of importedAssets) {
      if (
        !state.libraryAssets.some(
          (existing) => existing.filePath === asset.filePath,
        )
      ) {
        state.libraryAssets.push(asset);
      }
      delete state.waveforms[asset.filePath];
    }

    state.libraryAssets = sortLibraryAssets(state.libraryAssets);
    return clone({ assets: importedAssets, skipped: [] });
  },
  exportRegionAsPackage: async (_regionId: string) => {},
  renderSongAudio: async (request: { fileName: string; mode: "mix" | "stems" }) => ({
    saved: true,
    cancelled: false,
    fileName: `${request.fileName}.${request.mode === "mix" ? "wav" : "zip"}`,
    fileCount: 1,
    missingFiles: [] as string[],
  }),
  cancelRenderSongAudio: async () => {},
  measureSongLoudness: async (request: { regionIds: string[]; trackIds: string[] }) => ({
    cancelled: false,
    songs: request.regionIds.map((regionId) => ({
      regionId,
      hasSignal: request.trackIds.length > 0,
      integratedLufs: -16,
      loudLufs: -14,
      loudnessRangeLu: 5,
      samplePeak: 0.5,
      tracksWithAudio: [...request.trackIds],
    })),
    missingFiles: [] as string[],
  }),
  cancelMeasureSongLoudness: async () => {},
  analyzeSong: async (request: {
    regionId: string;
    clickTrackIds: string[];
    musicTempoTrackIds: string[];
    keyTrackIds: string[];
    guideTrackIds: string[];
  }) => {
    const region = state.song.regions.find((candidate) => candidate.id === request.regionId);
    return {
      cancelled: false,
      regionId: request.regionId,
      regionStartSeconds: region?.startSeconds ?? 0,
      regionEndSeconds: region?.endSeconds ?? 0,
      renderStartSeconds: region?.startSeconds ?? 0,
      viewScale: 1,
      tempo:
        request.clickTrackIds.length > 0 || request.musicTempoTrackIds.length > 0
          ? (() => {
              const segments = [{ startSeconds: 0, bpm: 120, beatsPerBar: 4, beatUnit: 4, bars: 8 }];
              const proposal = {
                tempoMarkers: [],
                signatureMarkers: [],
                currentBpm: state.song.bpm,
                currentSignature: state.song.timeSignature,
                unchanged: true,
              };
              return {
                analysis: { segments, warnings: [], beatCount: 32, downbeatKnown: true },
                proposal,
                simplified: { segments, proposal },
                initial: { segments, proposal },
                asEighths: null,
              };
            })()
          : null,
      guide:
        request.guideTrackIds.length > 0
          ? { analysis: { announcements: [], groups: [] }, speechRecognition: false }
          : null,
      key:
        request.keyTrackIds.length > 0
          ? {
              analysis: {
                key: "D",
                confidence: 0.2,
                alternative: null,
                relativeDoubt: false,
                tuningCents: 0,
                candidates: [{ key: "D", score: 0.8 }],
                sections: [],
              },
              currentKey: region?.key ?? null,
              transposeSemitones: region?.transposeSemitones ?? 0,
            }
          : null,
      missingFiles: [] as string[],
    };
  },
  cancelAnalyzeSong: async () => {},
  speechModelStatus: async () => ({ supported: true, downloaded: false, sizeBytes: 59_707_625 }),
  downloadSpeechModel: async () => ({ supported: true, downloaded: true, sizeBytes: 59_707_625 }),
  listenToSpeechModelProgress: async (_handler: (event: { fraction: number }) => void) =>
    () => {},
  listenToSongAnalysisProgress: async (_handler: (event: { fraction: number }) => void) =>
    () => {},
  applySongAnalysis: async () => clone(buildSnapshot()),
  listenToLevelSongsProgress: async (
    _handler: (event: { fraction: number; songsDone: number; songCount: number }) => void,
  ) => () => {},
  listenToRenderAudioProgress: async (
    _handler: (event: { fraction: number; stage: string }) => void,
  ) => () => {},
  importSongPackage: async (_packagePath: string, _insertAtSeconds: number) => {
    addImportedPackageAsset();
    replaceSong({
      ...state.song,
      projectRevision: state.projectRevision + 1,
    });
    return clone({
      snapshot: buildSnapshot(),
      libraryAssets: state.libraryAssets,
    } satisfies SongPackageImportResponse);
  },
  // Progress-emitting path-based import used by the timeline .ltpkg drop and
  // the compact view. Returns just the snapshot (callers refresh the library
  // separately), mirroring the real importSongPackageFromPathWithProgress.
  importSongPackageFromPathWithProgress: async (
    _packagePath: string,
    _insertAtSeconds: number,
  ) => {
    addImportedPackageAsset();
    replaceSong({
      ...state.song,
      projectRevision: state.projectRevision + 1,
    });
    return clone(buildSnapshot());
  },
  resolveMissingFile: async (oldPath: string, newPath: string) => {
    state.libraryAssets = sortLibraryAssets(
      state.libraryAssets.map((asset) =>
        asset.filePath === oldPath
          ? {
              ...asset,
              filePath: newPath,
              fileName: newPath.split(/[\\/]/).pop() ?? newPath,
              isMissing: false,
            }
          : asset,
      ),
    );
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) =>
        clip.filePath === oldPath
          ? {
              ...clip,
              filePath: newPath,
              waveformKey: newPath,
              isMissing: false,
            }
          : clip,
      ),
    });
    if (state.waveforms[oldPath]) {
      state.waveforms[newPath] = {
        ...state.waveforms[oldPath],
        waveformKey: newPath,
      };
      delete state.waveforms[oldPath];
    }
    return clone(buildSnapshot());
  },
  deleteLibraryAsset: async (filePath: string) => {
    state.libraryAssets = state.libraryAssets.filter(
      (asset) => asset.filePath !== filePath,
    );
    delete state.waveforms[filePath];
    return clone(state.libraryAssets);
  },
  forgetLibraryAssets: async (filePaths: string[]) => {
    // Mirrors the backend: manifest entries only, and never one a clip uses.
    const inUse = new Set(state.song.clips.map((clip) => clip.filePath));
    const doomed = new Set(filePaths.filter((path) => !inUse.has(path)));
    state.libraryAssets = state.libraryAssets.filter(
      (asset) => !doomed.has(asset.filePath),
    );
    return clone(state.libraryAssets);
  },
  moveLibraryAsset: async (filePath: string, folderPath?: string | null) => {
    state.libraryAssets = sortLibraryAssets(
      state.libraryAssets.map((asset) =>
        asset.filePath === filePath
          ? {
              ...asset,
              folderPath: folderPath ?? null,
            }
          : asset,
      ),
    );
    if (folderPath && !state.libraryFolders.includes(folderPath)) {
      state.libraryFolders = [...state.libraryFolders, folderPath].sort(
        (left, right) => left.localeCompare(right),
      );
    }
    return clone(state.libraryAssets);
  },
  createLibraryFolder: async (folderPath: string) => {
    if (!state.libraryFolders.includes(folderPath)) {
      state.libraryFolders = [...state.libraryFolders, folderPath].sort(
        (left, right) => left.localeCompare(right),
      );
    }
    return clone(state.libraryFolders);
  },
  renameLibraryFolder: async (from: string, to: string) => {
    state.libraryFolders = state.libraryFolders
      .map((folderPath) => (folderPath === from ? to : folderPath))
      .sort((left, right) => left.localeCompare(right));
    state.libraryAssets = sortLibraryAssets(
      state.libraryAssets.map((asset) => ({
        ...asset,
        folderPath: asset.folderPath === from ? to : asset.folderPath,
      })),
    );
    return clone(state.libraryAssets);
  },
  deleteLibraryFolder: async (folderPath: string) => {
    state.libraryFolders = state.libraryFolders.filter(
      (entry) => entry !== folderPath,
    );
    state.libraryAssets = sortLibraryAssets(
      state.libraryAssets.map((asset) => ({
        ...asset,
        folderPath: asset.folderPath === folderPath ? null : asset.folderPath,
      })),
    );
    return clone(state.libraryAssets);
  },
  playTransport: async () => {
    state.playbackState = "playing";
    return clone(buildSnapshot());
  },
  pauseTransport: async () => {
    state.playbackState = "paused";
    return clone(buildSnapshot());
  },
  stopTransport: async () => {
    state.playbackState = "stopped";
    state.playbackPositionSeconds = 0;
    state.pendingMarkerJump = null;
    state.pendingAutomationCue = null;
    state.activeVamp = null;
    return clone(buildSnapshot());
  },
  seekTransport: async (positionSeconds: number) => {
    state.playbackPositionSeconds = Math.max(0, positionSeconds);
    return clone(buildSnapshot());
  },
  prewarmTimelineSeek: async (_positionSeconds: number) => {},
  toggleVamp: async (mode: AppSettings["vampMode"], bars?: number) => {
    if (state.activeVamp) {
      state.activeVamp = null;
      return clone(buildSnapshot());
    }

    if (mode !== "bars") {
      const markers = [...state.song.sectionMarkers].sort((left, right) => left.startSeconds - right.startSeconds);
      const currentMarker =
        [...markers]
          .reverse()
          .find(
            (marker) => state.playbackPositionSeconds >= marker.startSeconds,
          ) ?? null;
      const startSeconds = currentMarker?.startSeconds ?? 0;
      const endSeconds =
        markers.find(
          (marker) => marker.startSeconds > startSeconds &&
            (mode === "section" || markerCategory(marker) === (mode === "cue" ? "cue" : "section")),
        )?.startSeconds ?? state.song.durationSeconds;
      state.activeVamp = { startSeconds, endSeconds };
      return clone(buildSnapshot());
    }

    const safeBars = Math.max(1, Math.floor(bars ?? 4));
    const secondsPerBar = (60 / Math.max(1, state.song.bpm)) * 4;
    const startSeconds =
      Math.floor(state.playbackPositionSeconds / secondsPerBar) * secondsPerBar;
    state.activeVamp = {
      startSeconds,
      endSeconds: startSeconds + secondsPerBar * safeBars,
    };
    return clone(buildSnapshot());
  },
  scheduleMarkerJump: async (targetMarkerId: string) => {
    const marker =
      state.song.sectionMarkers.find((entry) => entry.id === targetMarkerId) ??
      null;
    if (!marker) {
      return clone(buildSnapshot());
    }

    const trigger = state.appSettings.globalJumpMode;
    const bars = Math.max(1, Math.floor(state.appSettings.globalJumpBars));

    if (trigger === "immediate") {
      state.playbackPositionSeconds = marker.startSeconds;
      state.pendingMarkerJump = null;
      return clone(buildSnapshot());
    }

    if (trigger === "next_marker" || trigger === "next_section" || trigger === "next_cue") {
      const hasMarkerAhead = state.song.sectionMarkers.some(
        (entry) => entry.startSeconds > state.playbackPositionSeconds &&
          (trigger === "next_marker" || markerCategory(entry) === (trigger === "next_cue" ? "cue" : "section")),
      );
      state.pendingMarkerJump = hasMarkerAhead
        ? createPendingJump(marker, trigger)
        : null;
      return clone(buildSnapshot());
    }

    state.pendingMarkerJump = createPendingJump(marker, `after_bars:${bars}`);
    return clone(buildSnapshot());
  },
  scheduleRegionJump: async (targetRegionId: string) => {
    const region =
      state.song.regions.find((entry) => entry.id === targetRegionId) ?? null;
    if (!region) {
      return clone(buildSnapshot());
    }

    const trigger = state.appSettings.songJumpTrigger;
    const bars = Math.max(1, Math.floor(state.appSettings.songJumpBars));
    const transition = state.appSettings.songTransitionMode;
    const transitionLabel: TransitionTypeLabel =
      transition === "fade_out" ? "fade_out:0.35" : "instant";

    if (trigger === "immediate" && transition === "instant") {
      state.playbackPositionSeconds = region.startSeconds;
      state.pendingMarkerJump = null;
      return clone(buildSnapshot());
    }

    if (trigger === "immediate") {
      state.pendingMarkerJump = {
        targetMarkerId: region.id,
        targetMarkerName: region.name,
        targetDigit: null,
        trigger: "immediate",
        executeAtSeconds: state.playbackPositionSeconds,
        targetSeconds: region.startSeconds,
        transition: transitionLabel,
      };
      return clone(buildSnapshot());
    }

    if (trigger === "next_marker" || trigger === "next_section" || trigger === "next_cue") {
      const hasMarkerAhead = state.song.sectionMarkers.some(
        (entry) => entry.startSeconds > state.playbackPositionSeconds &&
          (trigger === "next_marker" || markerCategory(entry) === (trigger === "next_cue" ? "cue" : "section")),
      );
      state.pendingMarkerJump = hasMarkerAhead
        ? createPendingJump(
            {
              id: region.id,
              name: region.name,
              startSeconds: region.startSeconds,
            },
            trigger,
            transitionLabel,
          )
        : null;
      return clone(buildSnapshot());
    }

    state.pendingMarkerJump = createPendingJump(
      {
        id: region.id,
        name: region.name,
        startSeconds: region.startSeconds,
      },
      trigger === "region_end" ? "region_end" : `after_bars:${bars}`,
      transitionLabel,
    );
    if (trigger === "after_bars") {
      const secondsPerBar = (60 / Math.max(1, state.song.bpm)) * 4;
      state.pendingMarkerJump.executeAtSeconds =
        state.playbackPositionSeconds + secondsPerBar * bars;
    }
    return clone(buildSnapshot());
  },
  cancelMarkerJump: async () => {
    state.pendingMarkerJump = null;
    return clone(buildSnapshot());
  },
  moveClip: async (clipId: string, timelineStartSeconds: number) => {
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) =>
        clip.id === clipId
          ? {
              ...clip,
              timelineStartSeconds,
            }
          : clip,
      ),
    });
    return clone(buildSnapshot());
  },
  moveClipLive: async (_clipId: string, _timelineStartSeconds: number) => {},
  moveClipsBatch: async (
    moves: Array<{
      clipId: string;
      timelineStartSeconds: number;
      targetTrackId?: string;
    }>,
  ) => {
    const movesByClipId = new Map(moves.map((move) => [move.clipId, move]));
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) => {
        const move = movesByClipId.get(clip.id);
        if (!move) {
          return clip;
        }
        return {
          ...clip,
          timelineStartSeconds: move.timelineStartSeconds,
          trackId: move.targetTrackId ?? clip.trackId,
        };
      }),
    });
    return clone(buildSnapshot());
  },
  moveClipsLiveBatch: async (
    _moves: Array<{ clipId: string; timelineStartSeconds: number }>,
  ) => {},
  deleteClip: async (clipId: string) => {
    replaceSong({
      ...state.song,
      clips: state.song.clips.filter((clip) => clip.id !== clipId),
    });
    return clone(buildSnapshot());
  },
  updateClipWindow: async (args: {
    clipId: string;
    sourceStartSeconds: number;
    durationSeconds: number;
  }) => {
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) =>
        clip.id === args.clipId
          ? {
              ...clip,
              sourceStartSeconds: Math.max(0, args.sourceStartSeconds),
              durationSeconds: Math.max(0.01, args.durationSeconds),
            }
          : clip,
      ),
    });
    return clone(buildSnapshot());
  },
  updateClipGain: async (clipIds: string[], gain: number) => {
    const ids = new Set(clipIds);
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) => (ids.has(clip.id) ? { ...clip, gain } : clip)),
    });
    return clone(buildSnapshot());
  },
  updateClipFades: async (
    clipIds: string[],
    fadeInSeconds: number | null,
    fadeOutSeconds: number | null,
    curves: {
      fadeInCurve?: { x: number; y: number } | null;
      fadeOutCurve?: { x: number; y: number } | null;
    } = {},
  ) => {
    const ids = new Set(clipIds);
    replaceSong({
      ...state.song,
      clips: state.song.clips.map((clip) => {
        if (!ids.has(clip.id)) return clip;
        const next = { ...clip };
        if (fadeInSeconds !== null) next.fadeInSeconds = fadeInSeconds > 0 ? fadeInSeconds : null;
        if (fadeOutSeconds !== null) next.fadeOutSeconds = fadeOutSeconds > 0 ? fadeOutSeconds : null;
        if (curves.fadeInCurve != null) next.fadeInCurve = curves.fadeInCurve;
        if (curves.fadeOutCurve != null) next.fadeOutCurve = curves.fadeOutCurve;
        return next;
      }),
    });
    return clone(buildSnapshot());
  },
  duplicateClip: async (clipId: string, timelineStartSeconds: number) => {
    const clip = state.song.clips.find((entry) => entry.id === clipId) ?? null;
    if (!clip) {
      return clone(buildSnapshot());
    }

    replaceSong({
      ...state.song,
      clips: [
        ...state.song.clips,
        {
          ...clip,
          id: nextId("clip"),
          timelineStartSeconds,
        },
      ],
    });
    return clone(buildSnapshot());
  },
  splitClip: async (clipId: string, splitSeconds: number) => {
    const clip = state.song.clips.find((entry) => entry.id === clipId) ?? null;
    if (!clip) {
      return clone(buildSnapshot());
    }

    const splitOffset = splitSeconds - clip.timelineStartSeconds;
    if (splitOffset <= 0 || splitOffset >= clip.durationSeconds) {
      return clone(buildSnapshot());
    }

    const nextClips = state.song.clips.flatMap((entry) => {
      if (entry.id !== clipId) {
        return [entry];
      }

      return [
        {
          ...entry,
          durationSeconds: splitOffset,
        },
        {
          ...entry,
          id: nextId("clip"),
          timelineStartSeconds: splitSeconds,
          sourceStartSeconds: entry.sourceStartSeconds + splitOffset,
          durationSeconds: entry.durationSeconds - splitOffset,
        },
      ];
    });

    replaceSong({
      ...state.song,
      clips: nextClips,
    });
    return clone(buildSnapshot());
  },
  createSongRegion: async (startSeconds: number, endSeconds: number) => {
    replaceSong({
      ...state.song,
      regions: [
        ...state.song.regions,
        createRegionFromSelection(startSeconds, endSeconds),
      ],
    });
    return clone(buildSnapshot());
  },
  createEmptySong: async (name?: string) => {
    const bpm = state.song.bpm > 0 ? state.song.bpm : 120;
    const beatsPerBar = (() => {
      const [num] = (state.song.timeSignature ?? "4/4").split("/");
      const parsed = Number(num);
      return Number.isFinite(parsed) && parsed > 0 ? parsed : 4;
    })();
    const barSeconds = (beatsPerBar * 60) / bpm;
    const anchor = state.song.regions.reduce(
      (max, region) => (region.endSeconds > max ? region.endSeconds : max),
      0,
    );
    const startSeconds = anchor + barSeconds;
    const endSeconds = startSeconds + barSeconds;
    const index = state.song.regions.length;
    const region = {
      id: nextId("region"),
      name: name?.trim() || `Song ${index + 1}`,
      startSeconds,
      endSeconds,
      transposeSemitones: 0,
      key: null,
      warpEnabled: false,
      warpSourceBpm: null,
      master: { gain: 1.0 },
      compactColumnWidthRem: null,
    };
    replaceSong({
      ...state.song,
      regions: [...state.song.regions, region],
    });
    return clone(buildSnapshot());
  },
  captureSongStructure: async (regionId: string) =>
    updateRegionStructure(regionId, (structure) => ({
      sections: mockSectionsFor(regionId),
      arrangements: structure?.arrangements ?? [],
      appliedArrangementId: null,
    })),
  saveSongArrangement: async (
    regionId: string,
    arrangement: { id: string; name: string; blocks: { id: string; sectionMarkerId: string }[] },
    apply: boolean,
  ) =>
    updateRegionStructure(regionId, (structure) => {
      const base = structure ?? {
        sections: mockSectionsFor(regionId),
        arrangements: [],
        appliedArrangementId: null,
      };
      const exists = base.arrangements.some((a) => a.id === arrangement.id);
      return {
        ...base,
        arrangements: exists
          ? base.arrangements.map((a) => (a.id === arrangement.id ? arrangement : a))
          : [...base.arrangements, arrangement],
        appliedArrangementId: apply ? arrangement.id : base.appliedArrangementId,
      };
    }),
  applySongArrangement: async (regionId: string, arrangementId: string | null) =>
    updateRegionStructure(regionId, (structure) =>
      structure ? { ...structure, appliedArrangementId: arrangementId } : structure,
    ),
  resetArrangementBlock: async (regionId: string, arrangementId: string, blockId: string) =>
    updateRegionStructure(regionId, (structure) =>
      structure
        ? {
            ...structure,
            arrangements: structure.arrangements.map((arrangement) =>
              arrangement.id === arrangementId
                ? {
                    ...arrangement,
                    blocks: arrangement.blocks.map((block) =>
                      block.id === blockId ? { ...block, edited: false } : block,
                    ),
                  }
                : arrangement,
            ),
          }
        : structure,
    ),
  deleteSongArrangement: async (regionId: string, arrangementId: string) =>
    updateRegionStructure(regionId, (structure) =>
      structure
        ? {
            ...structure,
            arrangements: structure.arrangements.filter((a) => a.id !== arrangementId),
            appliedArrangementId:
              structure.appliedArrangementId === arrangementId
                ? null
                : structure.appliedArrangementId,
          }
        : structure,
    ),
  discardSongStructure: async (regionId: string) =>
    updateRegionStructure(regionId, () => undefined),
  updateSongRegion: async (args: {
    regionId: string;
    name?: string;
    startSeconds?: number;
    endSeconds?: number;
  }) => {
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) =>
        region.id === args.regionId
          ? {
              ...region,
              name: args.name ?? region.name,
              startSeconds: args.startSeconds ?? region.startSeconds,
              endSeconds: args.endSeconds ?? region.endSeconds,
            }
          : region,
      ),
    });
    return clone(buildSnapshot());
  },
  updateLiveClipGain: async (_clipIds: string[], _gain: number) => {},
  updateLiveRegionMasterGain: async (
    _regionId: string,
    _masterGain: number,
  ) => {
    // Mock: realtime stream is a no-op (no audio engine in tests).
  },
  updateSongRegionMasterGain: async (regionId: string, masterGain: number) => {
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) =>
        region.id === regionId
          ? { ...region, master: { gain: masterGain } }
          : region,
      ),
    });
    return clone(buildSnapshot());
  },
  updateSongRegionMasterGains: async (
    gains: { regionId: string; masterGain: number }[],
  ) => {
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) => {
        const entry = gains.find((gain) => gain.regionId === region.id);
        return entry
          ? { ...region, master: { ...region.master, gain: entry.masterGain } }
          : region;
      }),
    });
    return clone(buildSnapshot());
  },
  updateSongRegionTranspose: async (
    regionId: string,
    transposeSemitones: number,
  ) => {
    // Mirrors the backend: mutate the region's transpose in place, preserving
    // every other field (crucially `key`, which drives the effective-key badge).
    replaceSong({
      ...state.song,
      regions: state.song.regions.map((region) => {
        if (region.id !== regionId) return region;
        const enableWarp = !region.warpEnabled &&
          transposeSemitones !== 0 &&
          region.transposeSemitones !== transposeSemitones;
        const disableWarp = region.warpEnabled &&
          transposeSemitones === 0 && region.warpSourceBpm === getEffectiveBpmAt(state.song, region.startSeconds);
        return {
          ...region,
          transposeSemitones,
          ...(enableWarp ? { warpEnabled: true, warpSourceBpm: getEffectiveBpmAt(state.song, region.startSeconds) } : {}),
          ...(disableWarp ? { warpEnabled: false } : {}),
        };
      }),
    });
    return clone(buildSnapshot());
  },
  deleteSongRegion: async (regionId: string) => {
    replaceSong({
      ...state.song,
      regions: state.song.regions.filter((region) => region.id !== regionId),
    });
    return clone(buildSnapshot());
  },
  upsertAutomationCue: async (cue: AutomationCueSummary) => {
    // Mirror the backend's contract: actions non-empty, at most one jump and it
    // must be last, jump targets carry the camelCase id field for their kind.
    const actions = cue.actions ?? [];
    if (actions.length === 0) {
      throw new Error("automation cue must have at least one action");
    }
    const jumpIndex = actions.findIndex((a) => a.type === "jump");
    const jumpCount = actions.filter((a) => a.type === "jump").length;
    if (jumpCount > 1) {
      throw new Error("a cue may contain at most one jump action");
    }
    if (jumpIndex >= 0 && jumpIndex !== actions.length - 1) {
      throw new Error("the jump action must be the last action of the cue");
    }
    for (const action of actions) {
      if (action.type !== "jump") continue;
      const target = action.target;
      if (target.kind === "marker" && typeof target.markerId !== "string") {
        throw new Error("invalid automation target: missing markerId");
      }
      if (target.kind === "region" && typeof target.regionId !== "string") {
        throw new Error("invalid automation target: missing regionId");
      }
      if (target.kind === "frame" && typeof target.seconds !== "number") {
        throw new Error("invalid automation target: missing seconds");
      }
    }

    const cues = (state.song.automationCues ?? []).filter(
      (candidate) => candidate.id !== cue.id,
    );
    replaceSong({
      ...state.song,
      automationCues: [...cues, clone(cue)].sort(
        (left, right) => left.atSeconds - right.atSeconds,
      ),
      // Creating a cue implies the automation track is present.
      automationTrack: state.song.automationTrack ?? { afterTrackId: null },
    });
    return clone(buildSnapshot());
  },
  deleteAutomationCue: async (cueId: string) => {
    replaceSong({
      ...state.song,
      automationCues: (state.song.automationCues ?? []).filter(
        (cue) => cue.id !== cueId,
      ),
    });
    if (state.pendingAutomationCue?.cueId === cueId) {
      state.pendingAutomationCue = null;
    }
    return clone(buildSnapshot());
  },
  upsertMixScene: async (scene: MixSceneSummary) => {
    // Edited in place, new at the end: the order is the scene slot order.
    const scenes = state.song.mixScenes ?? [];
    const exists = scenes.some((candidate) => candidate.id === scene.id);
    replaceSong({
      ...state.song,
      mixScenes: exists
        ? scenes.map((candidate) => (candidate.id === scene.id ? clone(scene) : candidate))
        : [...scenes, clone(scene)],
    });
    return clone(buildSnapshot());
  },
  reorderMixScenes: async (sceneIds: string[]) => {
    const scenes = state.song.mixScenes ?? [];
    const ordered = sceneIds
      .map((id) => scenes.find((scene) => scene.id === id))
      .filter((scene): scene is MixSceneSummary => Boolean(scene));
    replaceSong({
      ...state.song,
      mixScenes: [...ordered, ...scenes.filter((scene) => !sceneIds.includes(scene.id))],
    });
    return clone(buildSnapshot());
  },
  triggerMixScene: async (sceneId: string, mode: MixSceneMode) => {
    if (!(state.song.mixScenes ?? []).some((scene) => scene.id === sceneId)) {
      return clone(buildSnapshot());
    }
    const engaged = state.activeMixSceneIds.includes(sceneId);
    const engage = mode === "apply" || (mode === "toggle" && !engaged);
    state.activeMixSceneIds = state.activeMixSceneIds.filter((id) => id !== sceneId);
    if (engage) state.activeMixSceneIds.push(sceneId);
    return clone(buildSnapshot());
  },
  deleteMixScene: async (sceneId: string) => {
    state.activeMixSceneIds = state.activeMixSceneIds.filter((id) => id !== sceneId);
    replaceSong({
      ...state.song,
      mixScenes: (state.song.mixScenes ?? []).filter((s) => s.id !== sceneId),
      // Drop applyScene actions / clear jump mixSceneId referencing it, mirroring
      // the backend's cleanup.
      automationCues: (state.song.automationCues ?? []).map((cue) => ({
        ...cue,
        actions: cue.actions
          .filter(
            (action) =>
              !(action.type === "applyScene" && action.sceneId === sceneId),
          )
          .map((action) =>
            action.type === "jump" && action.mixSceneId === sceneId
              ? { ...action, mixSceneId: null }
              : action,
          ),
      })),
    });
    return clone(buildSnapshot());
  },
  addAutomationTrack: async (afterTrackId: string | null = null) => {
    replaceSong({
      ...state.song,
      automationTrack: { afterTrackId },
    });
    return clone(buildSnapshot());
  },
  removeAutomationTrack: async () => {
    // Removing the track clears every cue (no ghost jumps).
    replaceSong({
      ...state.song,
      automationCues: [],
      automationTrack: null,
    });
    state.pendingAutomationCue = null;
    return clone(buildSnapshot());
  },
  setAutomationTrackPosition: async (afterTrackId: string | null) => {
    replaceSong({
      ...state.song,
      automationTrack: { afterTrackId },
    });
    return clone(buildSnapshot());
  },
  createSectionMarker: async (
    startSeconds: number,
    options?: {
      kind?: MarkerKind;
      variant?: number | null;
      name?: string;
    },
  ) => {
    const markerNumber = state.song.sectionMarkers.length + 1;
    // Mirror the backend: a typed marker keeps its kind/variant and the
    // caller-supplied localized name; an untyped one falls back to "custom"
    // and a generated name. Markers are song-level and never require a region
    // to contain them.
    replaceSong({
      ...state.song,
      sectionMarkers: [
        ...state.song.sectionMarkers,
        {
          id: nextId("section"),
          name: options?.name?.trim() || `Marker ${markerNumber}`,
          startSeconds: Math.max(0, startSeconds),
          digit: null,
          kind: options?.kind ?? "custom",
          variant: options?.variant ?? null,
        },
      ],
    });
    return clone(buildSnapshot());
  },
  updateSectionMarker: async (args: {
    sectionId: string;
    name?: string;
    startSeconds?: number;
  }) => {
    replaceSong({
      ...state.song,
      sectionMarkers: state.song.sectionMarkers.map((marker) =>
        marker.id === args.sectionId
          ? {
              ...marker,
              name: args.name ?? marker.name,
              startSeconds: args.startSeconds ?? marker.startSeconds,
            }
          : marker,
      ),
    });
    return clone(buildSnapshot());
  },
  deleteSectionMarker: async (sectionId: string) => {
    replaceSong({
      ...state.song,
      sectionMarkers: state.song.sectionMarkers.filter(
        (marker) => marker.id !== sectionId,
      ),
    });
    return clone(buildSnapshot());
  },
  assignSectionMarkerDigit: async (sectionId: string, digit: number | null) => {
    replaceSong({
      ...state.song,
      sectionMarkers: state.song.sectionMarkers.map((marker) =>
        marker.id === sectionId
          ? {
              ...marker,
              digit,
            }
          : marker,
      ),
    });
    return clone(buildSnapshot());
  },
  createTrack: async (args: {
    name: string;
    kind: TrackKind;
    insertAfterTrackId?: string | null;
    parentTrackId?: string | null;
  }) => {
    const nextTracks = [...state.song.tracks];
    nextTracks.splice(
      getTrackInsertIndex(
        args.insertAfterTrackId ?? null,
        args.parentTrackId ?? null,
      ),
      0,
      {
        id: nextId("track"),
        name: args.name,
        kind: args.kind,
        parentTrackId: args.parentTrackId ?? null,
        depth: 0,
        hasChildren: false,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        audioTo: args.parentTrackId ? "inherit" : "master",
        transposeEnabled: false,
      },
    );
    replaceSong({
      ...state.song,
      tracks: nextTracks,
    });
    return clone(buildSnapshot());
  },
  createClip: async (args: CreateClipArgs) =>
    testDesktopApiMock.createClipsBatch([args]),
  createClipsBatch: async (args: CreateClipArgs[]) => {
    const nextClips = [...state.song.clips];
    for (const entry of args) {
      const track = getTrack(entry.trackId);
      const asset = findLibraryAsset(entry.filePath);
      const durationSeconds = asset?.durationSeconds ?? 180;
      nextClips.push({
        id: nextId("clip"),
        trackId: entry.trackId,
        trackName: track?.name ?? entry.trackId,
        filePath: entry.filePath,
        waveformKey: entry.filePath,
        isMissing: false,
        timelineStartSeconds: Math.max(0, entry.timelineStartSeconds),
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: durationSeconds,
        sourceDurationSeconds: durationSeconds,
        durationSeconds,
        gain: 1,
      });
    }
    replaceSong({
      ...state.song,
      clips: nextClips,
    });
    return clone(buildSnapshot());
  },
  createClipsWithAutoTracks: async (
    args: Array<{ filePath: string; timelineStartSeconds: number }>,
  ) => {
    const nextTracks = [...state.song.tracks];
    const nextClips = [...state.song.clips];
    for (const entry of args) {
      const stem =
        entry.filePath
          .split(/[\\/]/)
          .pop()
          ?.replace(/\.[^.]+$/, "") ?? entry.filePath;
      const trackId = nextId("track");
      nextTracks.push({
        id: trackId,
        name: stem,
        kind: "audio",
        parentTrackId: null,
        depth: 0,
        hasChildren: false,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        transposeEnabled: true,
        audioTo: "master",
        color: null,
        autoCreated: true,
      });
      const asset = findLibraryAsset(entry.filePath);
      const durationSeconds = asset?.durationSeconds ?? 180;
      nextClips.push({
        id: nextId("clip"),
        trackId,
        trackName: stem,
        filePath: entry.filePath,
        waveformKey: entry.filePath,
        isMissing: false,
        timelineStartSeconds: Math.max(0, entry.timelineStartSeconds),
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: durationSeconds,
        sourceDurationSeconds: durationSeconds,
        durationSeconds,
        gain: 1,
      });
    }
    replaceSong({
      ...state.song,
      tracks: nextTracks,
      clips: nextClips,
    });
    return clone(buildSnapshot());
  },
  createAudioTracksWithClips: async (
    args: Array<{
      trackName: string;
      filePath: string;
      timelineStartSeconds: number;
    }>,
  ) => {
    const nextTracks = [...state.song.tracks];
    const nextClips = [...state.song.clips];
    for (const entry of args) {
      const trackId = nextId("track");
      nextTracks.push({
        id: trackId,
        name: entry.trackName,
        kind: "audio",
        parentTrackId: null,
        depth: 0,
        hasChildren: false,
        volume: 1,
        pan: 0,
        muted: false,
        solo: false,
        transposeEnabled: true,
        audioTo: "master",
        color: null,
        autoCreated: false,
      });
      const asset = findLibraryAsset(entry.filePath);
      const durationSeconds = asset?.durationSeconds ?? 180;
      nextClips.push({
        id: nextId("clip"),
        trackId,
        trackName: entry.trackName,
        filePath: entry.filePath,
        waveformKey: entry.filePath,
        isMissing: false,
        timelineStartSeconds: Math.max(0, entry.timelineStartSeconds),
        sourceStartSeconds: 0,
        sourceWindowDurationSeconds: durationSeconds,
        sourceDurationSeconds: durationSeconds,
        durationSeconds,
        gain: 1,
      });
    }
    replaceSong({
      ...state.song,
      tracks: nextTracks,
      clips: nextClips,
    });
    return clone(buildSnapshot());
  },
  moveClipToTrack: async (args: { clipId: string; targetTrackId: string }) => {
    const sourceClip = state.song.clips.find((clip) => clip.id === args.clipId);
    if (!sourceClip) return clone(buildSnapshot());
    const previousTrackId = sourceClip.trackId;
    const target = getTrack(args.targetTrackId);
    const nextClips = state.song.clips.map((clip) =>
      clip.id === args.clipId
        ? { ...clip, trackId: args.targetTrackId, trackName: target?.name ?? args.targetTrackId }
        : clip,
    );
    // Prune the previous track if it was auto-created and now has no clips.
    const previousTrack = getTrack(previousTrackId);
    const previousStillUsed = nextClips.some(
      (clip) => clip.trackId === previousTrackId,
    );
    const nextTracks =
      previousTrack?.autoCreated && !previousStillUsed
        ? state.song.tracks.filter((track) => track.id !== previousTrackId)
        : state.song.tracks;
    replaceSong({
      ...state.song,
      clips: nextClips,
      tracks: nextTracks,
    });
    return clone(buildSnapshot());
  },
  moveTrack: async (args: {
    trackId: string;
    insertAfterTrackId?: string | null;
    insertBeforeTrackId?: string | null;
    parentTrackId?: string | null;
  }) => {
    const tracks = [...state.song.tracks];
    const startIndex = tracks.findIndex((track) => track.id === args.trackId);
    if (startIndex < 0) {
      return clone(buildSnapshot());
    }

    const rootDepth = tracks[startIndex]?.depth ?? 0;
    let endIndex = startIndex + 1;
    while ((tracks[endIndex]?.depth ?? -1) > rootDepth) {
      endIndex += 1;
    }

    const block = tracks.splice(startIndex, endIndex - startIndex);
    const nextParentTrackId = args.parentTrackId ?? null;
    const previousParentTrackId = block[0]?.parentTrackId ?? null;
    const shouldForceInheritRoute =
      nextParentTrackId !== null && previousParentTrackId !== nextParentTrackId;
    block[0] = {
      ...block[0],
      parentTrackId: nextParentTrackId,
      audioTo: shouldForceInheritRoute ? "inherit" : block[0].audioTo,
    };

    const insertIndex = args.insertBeforeTrackId
      ? Math.max(
          0,
          tracks.findIndex((track) => track.id === args.insertBeforeTrackId),
        )
      : (() => {
          if (args.insertAfterTrackId) {
            const anchorIndex = tracks.findIndex(
              (track) => track.id === args.insertAfterTrackId,
            );
            if (anchorIndex >= 0) {
              const anchorDepth = tracks[anchorIndex]?.depth ?? 0;
              let end = anchorIndex + 1;
              while ((tracks[end]?.depth ?? -1) > anchorDepth) {
                end += 1;
              }
              return end;
            }
          }

          return getTrackInsertIndex(null, nextParentTrackId);
        })();

    tracks.splice(insertIndex, 0, ...block);
    replaceSong({
      ...state.song,
      tracks,
    });
    return clone(buildSnapshot());
  },
  updateTrack: async (args: { trackId: string; name?: string }) => {
    replaceSong({
      ...state.song,
      tracks: state.song.tracks.map((track) =>
        track.id === args.trackId
          ? { ...track, name: args.name ?? track.name }
          : track,
      ),
    });
    return clone(buildSnapshot());
  },
  splitTrackChannels: async (args: { trackId: string; leftName: string; rightName: string }) => {
    const index = state.song.tracks.findIndex((track) => track.id === args.trackId);
    if (index < 0) {
      throw new Error(`track not found: ${args.trackId}`);
    }
    const original = state.song.tracks[index];
    const rightId = `${original.id}-r`;
    const tracks = [...state.song.tracks];
    tracks.splice(
      index,
      1,
      { ...original, name: args.leftName, channelMode: "left" },
      { ...original, id: rightId, name: args.rightName, channelMode: "right" },
    );
    const copies = state.song.clips
      .filter((clip) => clip.trackId === args.trackId)
      .map((clip) => ({ ...clip, id: `${clip.id}-r`, trackId: rightId }));
    replaceSong({ ...state.song, tracks, clips: [...state.song.clips, ...copies] });
    return clone(buildSnapshot());
  },
  updateTrackChannelMode: async (args: {
    trackId: string;
    channelMode: "stereo" | "mono" | "left" | "right";
  }) => {
    replaceSong({
      ...state.song,
      tracks: state.song.tracks.map((track) =>
        track.id === args.trackId ? { ...track, channelMode: args.channelMode } : track,
      ),
    });
    return clone(buildSnapshot());
  },
  updateTrackGuide: async (args: { trackId: string; guide: boolean | null }) => {
    const tracks = state.song.tracks.map((track) =>
      track.id === args.trackId
        ? { ...track, guide: args.guide, isGuide: args.guide ?? Boolean(track.isGuide) }
        : track,
    );
    const guideIds = new Set(tracks.filter((track) => track.isGuide).map((track) => track.id));
    // Como el backend: una canción tiene guía si suena en ella alguna pista guía.
    const regions = state.song.regions.map((region) => ({
      ...region,
      hasGuideTrack: state.song.clips.some(
        (clip) =>
          guideIds.has(clip.trackId) &&
          Math.max(clip.timelineStartSeconds, region.startSeconds) + 0.01 <
            Math.min(clip.timelineStartSeconds + clip.durationSeconds, region.endSeconds),
      ),
    }));
    replaceSong({ ...state.song, tracks, regions });
    return clone(buildSnapshot());
  },
  updateTrackMatchAliases: async (args: { trackId: string; aliases: string[] }) => {
    replaceSong({
      ...state.song,
      tracks: state.song.tracks.map((track) =>
        track.id === args.trackId ? { ...track, matchAliases: [...args.aliases] } : track,
      ),
    });
    return clone(buildSnapshot());
  },
  updateTrackMixRealtime: async (_args: {
    trackId: string;
    muted?: boolean;
    solo?: boolean;
    volume?: number;
    pan?: number;
  }) => {},
  commitTrackMixChange: async (args: {
    trackId: string;
    muted?: boolean;
    solo?: boolean;
    volume?: number;
    pan?: number;
    audioTo?: string;
  }) => {
    replaceSong({
      ...state.song,
      tracks: state.song.tracks.map((track) =>
        track.id === args.trackId
          ? {
              ...track,
              muted: args.muted ?? track.muted,
              solo: args.solo ?? track.solo,
              volume: args.volume ?? track.volume,
              pan: args.pan ?? track.pan,
              audioTo: args.audioTo ?? track.audioTo,
            }
          : track,
      ),
    });
    return clone(buildSnapshot());
  },
  setMetronomeEnabledRealtime: async (enabled: boolean) => {
    state.appSettings = { ...state.appSettings, metronomeEnabled: enabled };
  },
  setMetronomeVolumeRealtime: async (volume: number) => {
    state.appSettings = { ...state.appSettings, metronomeVolume: volume };
  },
  setVoiceGuideVolumeRealtime: async (volume: number) => {
    state.appSettings = { ...state.appSettings, voiceGuideVolume: volume };
  },
  setPadVolumeRealtime: async (volume: number) => {
    state.appSettings = { ...state.appSettings, padVolume: volume };
  },
  getInstalledLanguages: async () => ({ texts: [], voices: [] }),
  getLanguagesCatalog: async () => ({ languages: [], offline: false }),
  downloadLanguage: async (_code: string, _kind: string) => ({ texts: [], voices: [] }),
  deleteLanguage: async (_code: string, _kind: string) => ({ texts: [], voices: [] }),
  listenToLanguageDownloadProgress: async () => () => {},
  getPadsCatalog: async () => ({ pads: [], orphanInstalled: [], offline: false }),
  downloadPad: async (_padId: string) => {},
  deletePad: async (_padId: string) => clone(state.appSettings),
  setPadConfigRealtime: async (settings: AppSettings) => {
    state.appSettings = { ...settings };
    return clone(state.appSettings);
  },
  loadPadKey: async (settings: AppSettings) => {
    state.appSettings = { ...settings };
    return clone(state.appSettings);
  },
  listenToPadDownloadProgress:
    async (_handler: (event: PadDownloadProgressEvent) => void) => () => {},
  createUserPad: async (name: string) => ({
    id: `user-${name.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`,
    name,
    description: "",
    sizeBytes: 0,
    downloadUrl: "",
    installed: false,
    keysPresent: 0,
    keysPresentMask: new Array(12).fill(false),
    isUser: true,
  }),
  renameUserPad: async (padId: string, name: string) => ({
    id: padId,
    name,
    description: "",
    sizeBytes: 0,
    downloadUrl: "",
    installed: false,
    keysPresent: 0,
    keysPresentMask: new Array(12).fill(false),
    isUser: true,
  }),
  assignPadKey: async (padId: string, keyIndex: number, _sourcePath: string) => {
    const mask = new Array(12).fill(false);
    mask[keyIndex] = true;
    return {
      id: padId,
      name: padId,
      description: "",
      sizeBytes: 0,
      downloadUrl: "",
      installed: false,
      keysPresent: 1,
      keysPresentMask: mask,
      isUser: true,
    };
  },
  clearPadKey: async (padId: string, _keyIndex: number) => ({
    id: padId,
    name: padId,
    description: "",
    sizeBytes: 0,
    downloadUrl: "",
    installed: false,
    keysPresent: 0,
    keysPresentMask: new Array(12).fill(false),
    isUser: true,
  }),
  deleteTrack: async (trackId: string) => {
    const track = getTrack(trackId);
    if (!track) {
      return clone(buildSnapshot());
    }

    const nextTracks = state.song.tracks
      .filter((entry) => entry.id !== trackId)
      .map((entry) =>
        entry.parentTrackId === trackId
          ? {
              ...entry,
              parentTrackId: track.parentTrackId ?? null,
            }
          : entry,
      );

    replaceSong({
      ...state.song,
      tracks: nextTracks,
      clips:
        track.kind === "audio"
          ? state.song.clips.filter((clip) => clip.trackId !== trackId)
          : state.song.clips,
    });
    return clone(buildSnapshot());
  },
  deleteTracks: async (trackIds: string[]) => {
    for (const trackId of trackIds) {
      const track = getTrack(trackId);
      if (!track) {
        continue;
      }
      const nextTracks = state.song.tracks
        .filter((entry) => entry.id !== trackId)
        .map((entry) =>
          entry.parentTrackId === trackId
            ? {
                ...entry,
                parentTrackId: track.parentTrackId ?? null,
              }
            : entry,
        );
      replaceSong({
        ...state.song,
        tracks: nextTracks,
        clips:
          track.kind === "audio"
            ? state.song.clips.filter((clip) => clip.trackId !== trackId)
            : state.song.clips,
      });
    }
    return clone(buildSnapshot());
  },
};
