import { GUEST_MIRRORED_EVENTS } from "./guestCommandTable";
import { guestCanInvoke, guestRouteFor } from "./guestRouting";
import { createGuestSettingsBridge } from "./guestSettings";
import type { NetworkRole } from "./networkRoles";
import type { PcoArrangement, PcoPlanItem } from "./charts/importedChart";

export type { PcoArrangement, PcoPlanItem };
import type { BlockedAudioDriver, CrossfadeCurve } from "./models";
import type { LibraryLayout } from "./remoteLayouts";
import type {
  CustomVoiceCue,
  DrumKit as RhythmDrumKit,
  LoopPattern as RhythmLoopPattern,
  LoopRowLiveState as RhythmLoopRowLiveState,
  OneShotSet as RhythmOneShotSet,
  DrumSampleRef as RhythmSampleRef,
  RhythmLibrary,
  RhythmMeterPayload,
  RhythmSampleEntry,
  RhythmPacksCatalog,
  RhythmPackProgress,
  UserSampleKind,
  LoopClockMode,
  LoopQuantize,
  AppSettings,
  TrackChannelMode,
  AudioDeviceStatusEvent,
  AudioFileImportPayload,
  AudioFilePathImportPayload,
  AudioMeterLevel,
  AudioOutputMeterLevel,
  AudioOutputCapture,
  AutomationCueSummary,
  AudioOutputDevices,
  CreateClipArgs,
  DesktopPerformanceSnapshot,
  LibraryAssetSummary,
  LibraryImportCompleteEvent,
  LibraryImportResult,
  LibraryImportProgressEvent,
  MarkerCategory,
  MarkerKind,
  MidiClipSummary,
  MixSceneMode,
  MixSceneSummary,
  OpenWithFile,
  PadCatalogEntry,
  InstalledLanguages,
  LanguageDownloadProgressEvent,
  LanguagePackKind,
  LanguagesCatalog,
  PadsCatalog,
  PadDownloadProgressEvent,
  ProjectLoadCompleteEvent,
  MidiRawMessage,
  ProjectLoadProgressEvent,
  RegionMeterLevel,
  RemoteFirewallStatus,
  RemoteServerInfo,
  SessionExportProgressEvent,
  SongView,
  StructureSectionSummary,
  SongPackageImportResponse,
  SystemResourceSnapshot,
  TrackKind,
  TransportLifecycleEvent,
  SongChart,
  TransportSnapshot,
  VideoClipProps,
  VideoCalibrationGrid,
  VideoAudioExtractProgress,
  VideoImportQuestion,
  DeviceVideoImportDone,
  VideoExportPayload,
  VideoLiveAction,
  VideoLiveState,
  VideoSyncStats,
  VideoDisplayOption,
  VideoOutputSettings,
  VideoOutputStatus,
  VideoAssetSummary,
  VideoImportResult,
  VideoLibraryStatus,
  VideoThumbnailStrip,
  VoiceGuideCountStyle,
  WaveformProgressEvent,
  WaveformReadyEvent,
  WaveformSummaryDto,
  WaveformWindowDto,
  TrackEq,
  EqPreset,
  CueEntryKind,
  CueImportPreview,
  CueApplyPackResult,
  CueAssignment,
  CuePackPreview,
  CuePlacementRequest,
  PlaceCueResult,
  CueItem,
  CueLibraryData,
  CuePack,
  CommunityPackDetail,
  CommunityPackList,
  CommunityPackSummary,
  CommunityUpload,
  CommunityUploadMeta,
} from "./models";

export * from "./models";

const tauriWindow = window as Window & {
  __TAURI_INTERNALS__?: unknown;
};

declare const __LIBRETRACKS_TAURI_PLATFORM__: string | undefined;

const tauriBuildPlatform =
  typeof __LIBRETRACKS_TAURI_PLATFORM__ === "string"
    ? __LIBRETRACKS_TAURI_PLATFORM__
    : "";

export const isTauriApp = Boolean(tauriWindow.__TAURI_INTERNALS__);

// Keep OS-specific flags for audio/device behaviour and a shared mobile flag
// for the touch layout, sandboxed file flows and desktop-only features.
export const isAndroidApp =
  isTauriApp &&
  (/android|androideabi/i.test(tauriBuildPlatform) ||
    /android/i.test(`${navigator.userAgent} ${navigator.platform ?? ""}`));
const isIPadDesktopUserAgent =
  /macintosh/i.test(navigator.userAgent) && navigator.maxTouchPoints > 1;
export const isIOSApp =
  isTauriApp &&
  (/ios/i.test(tauriBuildPlatform) ||
    /iphone|ipad|ipod/i.test(
      `${navigator.userAgent} ${navigator.platform ?? ""}`,
    ) ||
    isIPadDesktopUserAgent);
export const isMobileApp = isAndroidApp || isIOSApp;

/**
 * Observer notified after every `invokeCommand` call. Exists so the desktop
 * app's perf HUD can build a per-command IPC profile without this package
 * depending on it (shared cannot import from apps/*).
 *
 * Null by default, so the instrumentation costs one null check per call when
 * nobody is watching. Registered by `perfMetrics.startPerfMetrics()`.
 */
export type IpcObserver = (
  command: string,
  durationMs: number,
  ok: boolean,
) => void;

let ipcObserver: IpcObserver | null = null;

export function setIpcObserver(observer: IpcObserver | null) {
  ipcObserver = observer;
}

/** What a command ended in. `result` or `error`, as the caller sees it. */
export type CommandOutcome =
  | { ok: true; result: unknown }
  | { ok: false; error: unknown };
/** One line of errors.log, handed over with the position that wrote it. */
export type BackendDiagnostic = { message: string; site: string };

export type CommandObserver = (
  command: string,
  args: Record<string, unknown> | undefined,
  outcome: CommandOutcome,
  /** False for `start_*` commands: the job has only begun. */
  finished: boolean,
) => void;

let commandObserver: CommandObserver | null = null;

/**
 * Observer of the outcome of every `invokeCommand` call, for the opt-in
 * reliability statistics (features/telemetry/operationTelemetry.ts). Separate
 * from {@link setIpcObserver}, whose single slot belongs to the perf HUD.
 */
export function setCommandObserver(observer: CommandObserver | null) {
  commandObserver = observer;
}

function notifyCommand(
  command: string,
  args: Record<string, unknown> | undefined,
  outcome: CommandOutcome,
  finished = !command.startsWith("start_"),
) {
  try {
    commandObserver?.(command, args, outcome, finished);
  } catch {
    // Statistics never change what a command returns.
  }
}

// --- Network sessions, guest mirror mode (docs/plans/completed/network-sessions) ---
//
// A device that joined a host runs this same UI against the HOST's session:
// session commands go to the host (which checks the guest's role), the ones
// about this device stay here, and the session events come relayed from the
// host under a prefix. Decided once at boot (main.tsx), before anything
// loads, and the app reloads to enter or leave it, so no screen ever mixes
// the two sessions.
let guestMirrorMode = false;
let guestRole: NetworkRole | null = null;

export function setGuestRole(role: NetworkRole | null) {
  guestRole = role;
}

export function setGuestMirrorMode(on: boolean) {
  guestMirrorMode = on;
}

export function isGuestMirrorMode() {
  return guestMirrorMode;
}

/** The event name to listen to for a session event in the current mode. */
export function sessionEventName(name: string) {
  return guestMirrorMode && GUEST_MIRRORED_EVENTS.has(name) ? `link-mirror://${name}` : name;
}

/**
 * How a job that a command left running in the background ended. The command
 * returned long before, so `invokeCommand` cannot tell.
 */
function reportJobFinished(
  command: string,
  args: Record<string, unknown> | undefined,
  outcome: CommandOutcome,
) {
  notifyCommand(command, args, outcome, true);
}

/** Exported for feature APIs that live in their own module (networkApi). */
export async function invokeCommand<T>(command: string, args?: Record<string, unknown>) {
  const { invoke } = await import("@tauri-apps/api/core");
  if (guestMirrorMode) {
    const route = guestRouteFor(command);
    if (route === "blocked") {
      throw new Error("guest:notAvailable");
    }
    if (route === "host") {
      if (!guestCanInvoke(guestRole, command)) throw new Error("guest:forbidden");
      try {
        const result = await invoke<T>("link_proxy_invoke", { command, args: args ?? {} });
        notifyCommand(command, args, { ok: true, result });
        return result;
      } catch (error) {
        notifyCommand(command, args, { ok: false, error });
        throw error;
      }
    }
  }
  // Only read the clock when someone is listening: an unobserved call pays a
  // single null check.
  const startedAt = ipcObserver ? performance.now() : 0;
  try {
    const result = await invoke<T>(command, args);
    ipcObserver?.(command, performance.now() - startedAt, true);
    notifyCommand(command, args, { ok: true, result });
    return result;
  } catch (error) {
    ipcObserver?.(command, performance.now() - startedAt, false);
    notifyCommand(command, args, { ok: false, error });
    // Central capture point for ALL command failures that surface to the
    // frontend — covers the many commands not explicitly instrumented on the
    // Rust side. Never let logging mask the original error: swallow its own
    // failure and re-throw the real one. Skip append_frontend_error itself to
    // avoid recursion if it ever fails.
    if (command !== "append_frontend_error") {
      const message = error instanceof Error ? error.message : String(error);
      void appendFrontendError(`invoke ${command} failed: ${message}`).catch(
        () => {},
      );
    }
    throw error;
  }
}

function isTransientAudioStateLockError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return message.includes("state locked");
}

async function waitForMs(delayMs: number): Promise<void> {
  await new Promise((resolve) => {
    window.setTimeout(resolve, delayMs);
  });
}

export async function listenToTransportLifecycle(
  handler: (event: TransportLifecycleEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<TransportLifecycleEvent>(sessionEventName("transport:lifecycle"), (event) => {
    handler(event.payload);
  });
}

/**
 * Desktop: the user pressed the window's close button. The backend holds the
 * close until the UI saves the session and calls {@link exitApp} (or
 * {@link cancelAppClose} to stay). A second click on the X closes regardless.
 */
export async function listenToAppCloseRequested(
  handler: () => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen("app:close-requested", () => {
    handler();
  });
}

/** What a song template organised in the last stem drop, for the toast. */
export type TemplateDropSummary = { matched: number; unmatched: number };

/**
 * Fired after a drop of audio files that a song template organised (the
 * default template, or a session whose tracks carry match aliases). Drops the
 * template did not touch fire nothing.
 */
export async function listenToTemplateDropSummary(
  handler: (summary: TemplateDropSummary) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<TemplateDropSummary>("song-template:drop-summary", (event) => {
    handler(event.payload);
  });
}

/** Sources the engine could not prepare because the disk is full. */
export interface DiskSpaceLowNotice {
  failedSources: number;
  neededMb: number;
  freeMb: number;
}

/**
 * Fired once per open/import when the PCM cache volume cannot take the
 * conversions the session needs; those tracks play silence until there is room.
 */
export async function listenToDiskSpaceLow(
  handler: (notice: DiskSpaceLowNotice) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<DiskSpaceLowNotice>("audio:disk-space-low", (event) => {
    handler(event.payload);
  });
}

/** Quit the app. The backend still flushes the session on the way out. */
export async function exitApp(): Promise<void> {
  return invokeCommand<void>("exit_app");
}

/**
 * Gira el teléfono a vertical u horizontal (menús de escribir texto, plan
 * portrait-text-modals) o lo deja girar con el sensor (`free`, letra y acordes
 * a pantalla completa). En escritorio el backend no hace nada.
 */
export async function setScreenOrientation(mode: "portrait" | "landscape" | "free"): Promise<void> {
  return invokeCommand<void>("set_screen_orientation", { mode });
}

export type StoreReviewOutcome = "requested" | "audioActive" | "unsupported";

/**
 * Ask the App Store / Google Play for its "rate this app" sheet. The backend
 * refuses ("audioActive") whenever any audio may be playing; the OS alone
 * decides whether the sheet actually appears.
 */
export async function requestStoreReview(): Promise<StoreReviewOutcome> {
  return invokeCommand<StoreReviewOutcome>("request_store_review");
}

/** Abort a close the backend was holding for the UI. */
export async function cancelAppClose(): Promise<void> {
  return invokeCommand<void>("cancel_app_close");
}

/**
 * Android: a volume was mounted or unmounted (microSD inserted, USB stick
 * plugged in over OTG, either removed). The backend has already refreshed its
 * volume list when this fires, so a listener just asks again — the storage
 * setting for its choices, the landing screen for the sessions on the volume.
 * Never fires on other platforms.
 */
export async function listenToStorageVolumesChanged(
  handler: () => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen("storage:volumes-changed", () => {
    handler();
  });
}

export async function listenToAudioMeters(
  handler: (levels: AudioMeterLevel[]) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<AudioMeterLevel[]>(sessionEventName("audio:meters"), (event) => {
    handler(event.payload);
  });
}

/** Estado en directo de loops y one shots (plan drum-loops). Solo llega
 * cuando cambia; el paso se pinta por ref + rAF, nunca con setState (D13). */
export async function listenToRhythmMeters(
  handler: (payload: RhythmMeterPayload) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<RhythmMeterPayload>(sessionEventName("audio:rhythm"), (event) => {
    handler(event.payload);
  });
}

export async function listenToAudioDeviceStatus(
  handler: (status: AudioDeviceStatusEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<AudioDeviceStatusEvent>("audio:device_status", (event) => {
    handler(event.payload);
  });
}

/** Fired when the app comes back from a long idle spell. The
 * payload is empty: take the flag with `takeAudioIdleWake`, which the UI also
 * polls when the page becomes visible. */
export async function listenToAudioIdleWake(
  handler: () => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen("audio:idle_wake", () => {
    handler();
  });
}

export async function takeAudioIdleWake(): Promise<boolean> {
  return invokeCommand<boolean>("take_audio_idle_wake");
}

/** Tells the engine host whether the window is minimised/hidden, for the
 * long-idle rule on desktop and iOS (Android reports it natively). */
export async function setAppHidden(hidden: boolean): Promise<void> {
  await invokeCommand<void>("set_app_hidden", { hidden });
}

/** Close and reopen the output device, as a restart of the app would. */
export async function reopenAudioOutput(): Promise<void> {
  await invokeCommand<void>("reopen_audio_output");
}

export async function listenToRegionMeters(
  handler: (levels: RegionMeterLevel[]) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<RegionMeterLevel[]>(sessionEventName("audio:region_meters"), (event) => {
    handler(event.payload);
  });
}

export async function listenToLibraryImportProgress(
  handler: (event: LibraryImportProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<LibraryImportProgressEvent>("library:import-progress", (event) => {
    handler(event.payload);
  });
}

export async function listenToSessionExportProgress(
  handler: (event: SessionExportProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<SessionExportProgressEvent>(
    "session:export-progress",
    (event) => {
      handler(event.payload);
    },
  );
}

export async function listenToProjectLoadProgress(
  handler: (event: ProjectLoadProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<ProjectLoadProgressEvent>(sessionEventName("project:load-progress"), (event) => {
    handler(event.payload);
  });
}

async function listenToProjectLoadComplete(
  handler: (event: ProjectLoadCompleteEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<ProjectLoadCompleteEvent>(sessionEventName("project:load-complete"), (event) => {
    handler(event.payload);
  });
}

async function listenToLibraryImportComplete(
  handler: (event: LibraryImportCompleteEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<LibraryImportCompleteEvent>("library:import-complete", (event) => {
    handler(event.payload);
  });
}

export async function listenToWaveformReady(
  handler: (event: WaveformReadyEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<WaveformReadyEvent>(sessionEventName("waveform:ready"), (event) => {
    handler(event.payload);
  });
}

/** Partial waveforms pushed while a file is being analysed. Several fire per
 * file, each covering more of it, until the matching `waveform:ready` arrives
 * with the full-resolution summary. */
export async function listenToWaveformProgress(
  handler: (event: WaveformProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<WaveformProgressEvent>(sessionEventName("waveform:progress"), (event) => {
    handler(event.payload);
  });
}

export async function listenToSettingsUpdated(
  handler: (settings: AppSettings) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<AppSettings>(sessionEventName("settings:updated"), async (event) => {
    handler(guestMirrorMode ? await guestSettings.overlay(event.payload) : event.payload);
  });
}

/**
 * Si el cortafuegos de Windows deja pasar al Remote en la red de ahora mismo.
 *
 * Tarda ~1 s (arranca PowerShell y carga sus módulos de red), así que se
 * consulta al abrir el panel del Remote y no en cada render.
 */
export async function getRemoteFirewallStatus(): Promise<RemoteFirewallStatus> {
  return invokeCommand<RemoteFirewallStatus>("get_remote_firewall_status");
}

/**
 * Crea la regla de entrada del Remote. **Saca un aviso de UAC**, así que solo
 * se llama desde un botón que el usuario pulsa a propósito.
 *
 * Devuelve el estado recomprobado, no un booleano: lo que quiere saber quien lo
 * pulsa es si ahora el móvil va a conectar.
 */
export async function allowRemoteThroughFirewall(): Promise<RemoteFirewallStatus> {
  return invokeCommand<RemoteFirewallStatus>("allow_remote_through_firewall");
}

/**
 * Un fichero de LibreTracks que el sistema nos manda abrir con la app YA en
 * marcha: una segunda instancia que el plugin de instancia única reenvía, o un
 * `Opened` de macOS.
 *
 * El caso de arranque en frío no pasa por aquí — el fichero llega mucho antes
 * de que exista este oyente y se recoge con {@link takePendingOpenWithFile}.
 */
export async function listenToOpenWithFile(
  handler: (file: OpenWithFile) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<OpenWithFile>("app:open-with-file", (event) => {
    handler(event.payload);
  });
}

/**
 * El fichero con el que se abrió la app, si lo hubo.
 *
 * Devuelve `null` en un arranque normal, y vacía el hueco al leerlo: una
 * recarga del WebView no debe reabrir la sesión por segunda vez. Llamarlo es
 * además lo que le dice al backend que ya hay interfaz escuchando, así que
 * registra antes {@link listenToOpenWithFile} o se perderá un fichero que
 * llegue entre medias.
 */
export async function takePendingOpenWithFile(): Promise<OpenWithFile | null> {
  return invokeCommand<OpenWithFile | null>("take_pending_open_with_file");
}

export async function listenToMidiRawMessage(
  handler: (message: MidiRawMessage) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<MidiRawMessage>("midi:raw_message", (event) => {
    handler(event.payload);
  });
}

/** One track's mix as the MIDI controller mirror holds it. */
export type MidiControllerTrackMix = {
  id: string;
  volume: number;
  pan: number;
  muted: boolean;
  solo: boolean;
  /** El EQ entero (plan track-eq-2): los controles de EQ lo mueven campo a campo. */
  eq?: TrackEq | null;
};

/**
 * Push the UI's view of the mix to the MIDI controller mirror (plan
 * midi-controllers, paso 03): the tracks, the visible strip order and the
 * active song's master. Called when they change, never per frame.
 */
export async function syncMidiController(args: {
  tracks: MidiControllerTrackMix[];
  stripOrder: string[];
  songMaster: { regionId: string; gain: number } | null;
  /** Go back to the first bank (the active song changed). */
  resetBank?: boolean;
}): Promise<void> {
  await invokeCommand("midi_controller_sync", args);
}

/** What MIDI controls moved since the last event (≤30 Hz). */
export type MidiMixChangedPayload = {
  tracks: Record<
    string,
    { volume?: number; pan?: number; muted?: boolean; solo?: boolean; eq?: TrackEq | null }
  >;
  songMaster?: { regionId: string; gain: number };
};

export async function listenToMidiMixChanged(
  handler: (payload: MidiMixChangedPayload) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<MidiMixChangedPayload>("midi:mix-changed", (event) => {
    handler(event.payload);
  });
}

/** The tracks the controller's 8 strips drive right now (paso 04). */
export type MidiBankState = { offset: number; size: number; trackIds: string[] };

export async function getMidiBank(): Promise<MidiBankState> {
  return invokeCommand<MidiBankState>("get_midi_bank");
}

export async function listenToMidiBankChanged(
  handler: (bank: MidiBankState) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<MidiBankState>("midi:bank-changed", (event) => {
    handler(event.payload);
  });
}

/** Transport state for the controller's LEDs (paso 06). */
export async function midiControllerTransport(transport: {
  playing: boolean;
  paused: boolean;
  vampActive: boolean;
}): Promise<void> {
  await invokeCommand("midi_controller_transport", { transport });
}

/** The scenes and the engaged ones, for the scene buttons' LEDs. */
export async function midiControllerScenes(scenes: {
  sceneIds: string[];
  activeSceneIds: string[];
}): Promise<void> {
  await invokeCommand("midi_controller_scenes", { scenes });
}

/** Light every bound control again (a controller plugged in late). */
export async function midiControllerResendFeedback(): Promise<void> {
  await invokeCommand("midi_controller_resend_feedback");
}

/** Counters that prove a fader sweep stays off the disk and the session lock. */
export type MidiControlDiagnostics = {
  messages: number;
  settingsDiskWrites: number;
  sessionLockTakes: number;
  trackCommits: number;
};

export async function getMidiControlDiagnostics(): Promise<MidiControlDiagnostics> {
  return invokeCommand<MidiControlDiagnostics>("get_midi_control_diagnostics");
}

export async function getTransportSnapshot(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("get_transport_snapshot");
}

/**
 * Audio-thread diagnostic counters from the running engine.
 *
 * Not used by the UI — it exists so end-to-end tests can assert engine
 * invariants against the real app rather than only against a unit harness. The
 * warp timing counters in particular (`warp_feed_gap_frames` and the fed/made
 * pair) are invisible in the output signal, so this is the only way to check
 * them with a real audio device in the loop.
 */
export async function getOwnershipDiagnostics(): Promise<
  Record<string, number | string | boolean>
> {
  return invokeCommand<Record<string, number | string | boolean>>(
    "get_ownership_diagnostics",
  );
}

export async function getSongView(): Promise<SongView | null> {
  // The UI never takes the peaks inline. They are every waveform of the whole
  // session in one message (base64, ~1.2 MB per 5-minute stem): a network
  // guest could not take it over Wi-Fi (36 MB on the first test), and on
  // Android a 120-stem setlist killed the WebView renderer, and the app with
  // it, the moment a song was added (2026-11-17). Worse, the copy that rode on
  // `song.waveforms` was a second, separately parsed copy of what
  // `waveformCache` already held. The timeline fetches peaks in small batches
  // (useSongWaveforms) for any clip that lacks them.
  const args = { includeWaveforms: false };
  const maxAttempts = 6;

  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    try {
      return await invokeCommand<SongView | null>("get_song_view", args);
    } catch (error) {
      if (!isTransientAudioStateLockError(error) || attempt === maxAttempts) {
        throw error;
      }
      await waitForMs(attempt * 25);
    }
  }

  return null;
}

export async function getProjectLoadProgressSnapshot(): Promise<ProjectLoadProgressEvent | null> {
  return invokeCommand<ProjectLoadProgressEvent | null>("get_project_load_progress_snapshot");
}

export async function getWaveformSummaries(
  waveformKeys: string[],
): Promise<WaveformSummaryDto[]> {
  return invokeCommand<WaveformSummaryDto[]>("get_waveform_summaries", { waveformKeys });
}

export async function getWaveformWindow(
  waveformKey: string,
  startSeconds: number,
  endSeconds: number,
  bucketCount: number,
): Promise<WaveformWindowDto | null> {
  if (!isTauriApp) return null;
  return invokeCommand<WaveformWindowDto | null>("get_waveform_window", {
    waveformKey,
    startSeconds,
    endSeconds,
    bucketCount,
  });
}

export async function getLibraryWaveformSummaries(
  filePaths: string[],
): Promise<WaveformSummaryDto[]> {
  return invokeCommand<WaveformSummaryDto[]>("get_library_waveform_summaries", { filePaths });
}

export async function getLibraryAssets(): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("get_library_assets");
}

export async function getLibraryFolders(): Promise<string[]> {
  return invokeCommand<string[]>("get_library_folders");
}

export async function getDesktopPerformanceSnapshot(): Promise<DesktopPerformanceSnapshot> {
  return invokeCommand<DesktopPerformanceSnapshot>("get_desktop_performance_snapshot");
}

export async function getAudioOutputMeter(): Promise<AudioOutputMeterLevel> {
  const maxAttempts = 6;
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    try {
      return await invokeCommand<AudioOutputMeterLevel>("get_audio_output_meter");
    } catch (error) {
      if (!isTransientAudioStateLockError(error) || attempt === maxAttempts) {
        throw error;
      }
      await waitForMs(attempt * 10);
    }
  }
  return { leftPeak: 0, rightPeak: 0 };
}

/**
 * E2E-only: capture the most recent final stereo output for spectral analysis.
 * The native command returns an error unless its build flag is enabled.
 */
export async function getAudioOutputCapture(): Promise<AudioOutputCapture> {
  const maxAttempts = 6;
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    try {
      return await invokeCommand<AudioOutputCapture>("get_audio_output_capture");
    } catch (error) {
      if (!isTransientAudioStateLockError(error) || attempt === maxAttempts) {
        throw error;
      }
      await waitForMs(attempt * 10);
    }
  }
  return { sampleRate: 0, left: [], right: [] };
}

export async function getSystemResourceSnapshot(): Promise<SystemResourceSnapshot> {
  return invokeCommand<SystemResourceSnapshot>("get_system_resource_snapshot");
}

export async function getSettings(): Promise<AppSettings> {
  if (guestMirrorMode) return guestSettings.read();
  return invokeCommand<AppSettings>("get_settings");
}

export async function saveSettings(settings: AppSettings): Promise<AppSettings> {
  if (guestMirrorMode) return guestSettings.save(settings);
  return invokeCommand<AppSettings>("save_settings", { settings });
}

const guestSettings = createGuestSettingsBridge(
  async (command: string, args?: Record<string, unknown>) => {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<AppSettings>(command, args);
  },
  invokeCommand,
  () => guestRole === "editor",
);

export async function updateAudioSettings(settings: AppSettings): Promise<AppSettings> {
  return invokeCommand<AppSettings>("update_audio_settings", { settings });
}

// Enumerating audio devices is expensive (~650ms with ASIO drivers) and gets
// triggered redundantly: React StrictMode double-fires effects in dev, and the
// app re-fetches when the Settings modal opens shortly after mount. Dedup
// in-flight calls and serve a cached result for a short window so the user
// doesn't pay the cost twice. Pass force=true from the explicit Refresh button.
let audioOutputDevicesInflight: Promise<AudioOutputDevices> | null = null;
let audioOutputDevicesCache: { value: AudioOutputDevices; at: number } | null = null;
const AUDIO_OUTPUT_DEVICES_TTL_MS = 2000;

export async function getAudioOutputDevices(
  options: { force?: boolean } = {},
): Promise<AudioOutputDevices> {
  if (!options.force) {
    if (audioOutputDevicesInflight) {
      return audioOutputDevicesInflight;
    }
    if (
      audioOutputDevicesCache &&
      Date.now() - audioOutputDevicesCache.at < AUDIO_OUTPUT_DEVICES_TTL_MS
    ) {
      return audioOutputDevicesCache.value;
    }
  }
  const request = invokeCommand<AudioOutputDevices>("get_audio_output_devices", {
    force: options.force ?? false,
  })
    .then((value) => {
      audioOutputDevicesCache = { value, at: Date.now() };
      return value;
    })
    .finally(() => {
      audioOutputDevicesInflight = null;
    });
  audioOutputDevicesInflight = request;
  return request;
}

export async function getBlockedAudioDrivers(): Promise<BlockedAudioDriver[]> {
  return invokeCommand<BlockedAudioDriver[]>("get_blocked_audio_drivers");
}

/** Take a driver off the blocklist. Follow with a forced device refresh so it
 * is probed again. */
export async function unblockAudioDriver(
  backend: string,
  deviceName: string,
): Promise<boolean> {
  return invokeCommand<boolean>("unblock_audio_driver", { backend, deviceName });
}

/** Show an ASIO driver's own settings window. Resolves when the user closes
 * it, with the devices listed again. The sound is off meanwhile. */
export async function openAudioDriverPanel(
  deviceName: string,
): Promise<AudioOutputDevices> {
  const value = await invokeCommand<AudioOutputDevices>("open_audio_driver_panel", {
    deviceName,
  });
  audioOutputDevicesCache = { value, at: Date.now() };
  return value;
}

export async function getMidiInputs(): Promise<string[]> {
  return invokeCommand<string[]>("get_midi_inputs");
}

/** The remote layouts saved in LibreTracks, by name. */
export async function listRemoteLayouts(): Promise<LibraryLayout[]> {
  return invokeCommand<LibraryLayout[]>("list_remote_layouts");
}

/** Both resolve to the library as it is afterwards. */
export async function renameRemoteLayout(id: string, name: string): Promise<LibraryLayout[]> {
  return invokeCommand<LibraryLayout[]>("rename_remote_layout", { id, name });
}

export async function deleteRemoteLayout(id: string): Promise<LibraryLayout[]> {
  return invokeCommand<LibraryLayout[]>("delete_remote_layout", { id });
}

/** A device saved a layout, or the main computer sent its own. */
export async function listenToRemoteLayouts(
  handler: (layouts: LibraryLayout[]) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<LibraryLayout[]>("remote-layouts:updated", (event) => {
    handler(event.payload);
  });
}

/** `null` while the Remote server is off. */
export async function getRemoteServerInfo(): Promise<RemoteServerInfo | null> {
  return invokeCommand<RemoteServerInfo | null>("get_remote_server_info");
}

/** Whether the Remote starts by itself when the app opens. */
export async function getRemoteStartOnLaunch(): Promise<boolean> {
  return invokeCommand<boolean>("get_remote_start_on_launch");
}

export async function setRemoteStartOnLaunch(enabled: boolean): Promise<boolean> {
  return invokeCommand<boolean>("set_remote_start_on_launch", { enabled });
}

/** Turns the Remote server on or off; resolves to its address, or `null` once off. */
export async function setRemoteEnabled(enabled: boolean): Promise<RemoteServerInfo | null> {
  return invokeCommand<RemoteServerInfo | null>("set_remote_enabled", { enabled });
}

export async function reportUiRenderMetric(renderMillis: number): Promise<void> {
  await invokeCommand("report_ui_render_metric", { renderMillis });
}

/** The language the UI is showing, for names the backend makes up. */
export async function setUiLanguage(language: string): Promise<void> {
  await invokeCommand("set_ui_language", { language });
}

export async function appendDebugLog(line: string): Promise<void> {
  await invokeCommand("append_debug_log", { line });
}

// Best-effort trace for the physical-iOS folder picker. Calls invoke directly
// so tracing cannot recurse through invokeCommand's error logger or prevent the
// actual picker command from running.
async function appendPickerDiagnostic(message: string): Promise<void> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("append_picker_diagnostic", { message });
  } catch {
    // Diagnostics must never change the file flow.
  }
}

// Best-effort append to the dedicated error log. Calls invoke directly (not
// invokeCommand) so a failure here can never recurse through the central
// error-capture wrapper. Always resolves; never throws.
export async function appendFrontendError(message: string): Promise<void> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("append_frontend_error", { message });
  } catch {
    // Logging must never break the app.
  }
}

/**
 * Empties the queue of lines the backend wrote to errors.log since the last
 * call, plus the panic that ended the previous run. The text stays on the
 * device: operationTelemetry.ts reduces it to codes before sending anything.
 */
export async function takeBackendDiagnostics(): Promise<BackendDiagnostic[]> {
  return invokeCommand<BackendDiagnostic[]>("take_backend_diagnostics");
}

export async function readErrorLog(): Promise<string> {
  return invokeCommand<string>("read_error_log");
}

export async function revealErrorLog(): Promise<void> {
  await invokeCommand("reveal_error_log");
}

/** Which diagnostics log a Settings action refers to. */
export type DiagnosticsLogKind = "errors" | "engine";

export type DiagnosticsLogView = {
  /** Absolute path of the file on disk. */
  path: string;
  totalBytes: number;
  /** True when older lines were left out of `contents`. */
  truncated: boolean;
  contents: string;
};

/**
 * Tail of one diagnostics log, for showing it inside the app. Copying to the
 * clipboard is not enough on a phone: there is no file manager to fall back to
 * and a long log does not survive the paste.
 */
export async function readDiagnosticsLog(
  kind: DiagnosticsLogKind,
  maxBytes?: number,
): Promise<DiagnosticsLogView> {
  return invokeCommand<DiagnosticsLogView>("read_diagnostics_log", {
    kind,
    maxBytes,
  });
}

/** Delete the accumulated contents; the logger recreates the file on demand. */
export async function clearDiagnosticsLog(kind: DiagnosticsLogKind): Promise<void> {
  await invokeCommand("clear_diagnostics_log", { kind });
}

/** Save the WHOLE log wherever the user picks. False when they cancel. */
export async function saveDiagnosticsLog(
  kind: DiagnosticsLogKind,
): Promise<boolean> {
  return invokeCommand<boolean>("save_diagnostics_log", { kind });
}

/** One app-specific external volume new sessions can be sent to (Android). */
export type StorageVolume = {
  /** Absolute path of the app's folder on that volume; also the stored value. */
  path: string;
  /**
   * Android's own order: 0 is the built-in storage and the rest are removable
   * (the documented contract of `getExternalFilesDirs`). The label the user
   * reads is derived from this, not from the path.
   */
  index: number;
  /**
   * Android's own, already localised name for the volume ("Tarjeta SD
   * SanDisk", "Unidad USB…"). The index cannot tell a microSD card from a USB
   * stick on OTG, so this is what names removable volumes. `null` when
   * Android does not say.
   */
  label: string | null;
  /** Free / total bytes, or `null` when the platform cannot answer. */
  freeBytes: number | null;
  totalBytes: number | null;
};

export type StorageVolumesInfo = {
  /**
   * Empty everywhere but Android, and a single entry on an Android phone with
   * no card. The Settings panel hides the control unless there is a real
   * choice to make.
   */
  volumes: StorageVolume[];
  /** What the user picked, whether or not it is plugged in right now. */
  selected: string | null;
  /**
   * Where sessions are ACTUALLY written. Differs from `selected` when the card
   * has been pulled out — the case the UI has to explain instead of quietly
   * writing somewhere else.
   */
  effective: string | null;
  /** False when `selected` names a volume that is not available now. */
  selectedAvailable: boolean;
};

export async function getStorageVolumes(): Promise<StorageVolumesInfo> {
  return invokeCommand<StorageVolumesInfo>("get_storage_volumes");
}

/**
 * Choose the volume NEW sessions are created on (`null` = the primary one).
 * Moves nothing: the sessions already made keep opening from where they are.
 */
export async function setSessionStorageVolume(
  volume: string | null,
): Promise<AppSettings> {
  return invokeCommand<AppSettings>("set_session_storage_volume", { volume });
}

export type DecodingCacheInfo = {
  /** Effective directory the engine writes decoded `.rf64` cache files into. */
  dir: string;
  /** Bytes currently occupied by cache files on disk. */
  sizeBytes: number;
  /** Configured maximum in GiB, or `null` for the automatic policy. */
  maxGb: number | null;
};

export async function getDecodingCacheInfo(): Promise<DecodingCacheInfo> {
  return invokeCommand<DecodingCacheInfo>("get_decoding_cache_info");
}

export async function setDecodingCacheDir(
  dir: string | null,
): Promise<AppSettings> {
  return invokeCommand<AppSettings>("set_decoding_cache_dir", { dir });
}

export async function setDecodingCacheMaxGb(
  maxGb: number | null,
): Promise<AppSettings> {
  return invokeCommand<AppSettings>("set_decoding_cache_max_gb", { maxGb });
}

/** Outcome of a cache purge. */
export interface PurgeCacheResult {
  /** Bytes actually reclaimed. */
  freedBytes: number;
  /**
   * Files that could not be deleted because something holds them open. While a
   * session is loaded the engine streams audio straight out of the PCM cache,
   * and on Windows an open file cannot be deleted — so this is nonzero and the
   * purge frees nothing. Surface it instead of reporting a successful purge.
   */
  filesInUse: number;
}

/** Delete all on-disk decoded-PCM and waveform cache files. */
export async function purgeDecodingCache(): Promise<PurgeCacheResult> {
  return invokeCommand<PurgeCacheResult>("purge_decoding_cache");
}

export async function createSong(): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_create_song");
}

/** One reusable `.lttemplate` file discovered in the default templates folder. */
export interface SessionTemplateSummary {
  name: string;
  path: string;
}

/** List the reusable session templates in the default templates folder. */
export async function listSessionTemplates(): Promise<SessionTemplateSummary[]> {
  return invokeCommand<SessionTemplateSummary[]>("list_session_templates");
}

/**
 * Save the currently loaded session as a portable `.lttemplate` file (structure,
 * folder hierarchy and routing only). Opens a save dialog; resolves false if the
 * user cancels.
 */
export async function saveSessionAsTemplate(): Promise<boolean> {
  return invokeCommand<boolean>("start_save_session_as_template");
}

/**
 * Save the current session as a `.lttemplate` at an explicit path, bypassing
 * the native save dialog. Used by the E2E automation seam (which cannot pilot
 * the dialog); not called from production UI.
 */
export async function saveSessionAsTemplateAt(
  templatePath: string,
): Promise<boolean> {
  return invokeCommand<boolean>("save_session_as_template_at", { templatePath });
}

/**
 * «Importar plantilla…» from this device: pick a `.lttemplate` and copy it into
 * the templates folder. Null if the user cancels the picker.
 */
export async function pickAndImportSessionTemplate(): Promise<SessionTemplateSummary | null> {
  return invokeCommand<SessionTemplateSummary | null>("pick_and_import_session_template");
}

/**
 * Copy a `.lttemplate` already on disk (a cloud download, a staged save) into
 * the templates folder. `nameHint` is the name to list it under when the
 * file's own name is not it. The same template twice is not duplicated.
 */
export async function importSessionTemplateFrom(
  sourcePath: string,
  nameHint?: string | null,
): Promise<SessionTemplateSummary> {
  return invokeCommand<SessionTemplateSummary>("import_session_template_from", {
    sourcePath,
    nameHint: nameHint ?? null,
  });
}

/** Create a new session from a template listed on the landing (known by path). */
export async function createSongFromTemplatePath(
  templatePath: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_create_song_from_template_path", {
    templatePath,
  });
}

/** Create a named session from a known template in a caller-chosen folder. */
export async function createSongFromTemplateNamed(
  templatePath: string,
  name: string,
  parentDir?: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_create_song_from_template_named_at", {
    templatePath,
    name,
    parentDir: parentDir ?? null,
  });
}

/** Create a new session from a template chosen via an open dialog. */
export async function createSongFromTemplateFile(): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_create_song_from_template_file");
}

export async function saveProject(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("save_project");
}

export async function saveProjectAs(): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_save_project_as");
}

export async function undoAction(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("undo_action");
}

export async function redoAction(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("redo_action");
}

export async function updateSongTempo(bpm: number): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_tempo", { bpm });
}

export async function updateSongRegionKey(
  regionId: string,
  key: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_key", {
    regionId,
    key,
  });
}

/** A key change as the UI sends it: timeline view seconds; no `id` = new. */
export type KeyChangeInput = {
  id?: string | null;
  startSeconds: number;
  key: string;
};

/**
 * Replaces a song's key changes (the starting key stays). Changes outside the
 * song or repeating the key already sounding are dropped. One undo step.
 */
export async function setSongRegionKeyChanges(
  regionId: string,
  changes: KeyChangeInput[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_region_key_changes", {
    regionId,
    changes,
  });
}

/** Replaces a song's lyrics and chords; `null` removes them. One undo step. */
export async function setSongRegionChart(
  regionId: string,
  chart: SongChart | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_region_chart", { regionId, chart });
}

export function setSongRegionCover(regionId: string, coverImage: string | null) {
  return invokeCommand<TransportSnapshot>("set_song_region_cover", { regionId, coverImage });
}

export function findSongCoverImages(paths: string[], folderName: string) {
  return invokeCommand<string[]>("find_song_cover_images", { paths, folderName });
}

/**
 * Persists the width (in rem) of a song's column in the compact view.
 * Pure view state — it never affects playback. Pass `null` to restore the
 * default width. The backend clamps the value to the supported range.
 */
export async function setSongRegionCompactWidth(
  regionId: string,
  widthRem: number | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_region_compact_width", {
    regionId,
    widthRem,
  });
}

export async function upsertSongTempoMarker(
  startSeconds: number,
  bpm: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("upsert_song_tempo_marker", { startSeconds, bpm });
}

/** Turn a tempo marker's ramp to the next tempo marker on or off. */
export async function setSongTempoMarkerRamp(
  markerId: string,
  ramp: boolean,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_tempo_marker_ramp", { markerId, ramp });
}

/** Dónde se edita la velocidad: un punto (marca de velocidad) o el arranque
 * de una canción (región). */
export type SpeedPointRef = { markerId: string } | { regionId: string };

/** Añade un punto de velocidad en `startSeconds` (vista) sin cambiar lo que
 * suena; con `bpm`, ya con ese tempo (un solo paso de deshacer). Si ya hay una
 * marca ahí, la convierte. */
export async function insertSongSpeedPoint(
  startSeconds: number,
  bpm?: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("insert_song_speed_point", {
    startSeconds,
    bpm: bpm ?? null,
  });
}

/** El tempo que suena desde un punto de velocidad o el arranque de una
 * canción: el audio cambia de velocidad hasta el siguiente punto. */
export async function setSongSpeedBpm(
  point: SpeedPointRef,
  bpm: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_speed_bpm", { point, bpm });
}

/** Rampa del carril de tempo desde un punto (marca o arranque de canción)
 * hasta el siguiente de su canción: el audio desliza de un tempo al otro. */
export async function setSongSpeedRamp(
  point: SpeedPointRef,
  ramp: boolean,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_speed_ramp", { point, ramp });
}

/** Convierte una marca de tempo en punto de velocidad, o la devuelve a solo
 * describir la grabación (el audio vuelve al ritmo anterior). */
export async function setSongTempoMarkerSpeed(
  markerId: string,
  changesSpeed: boolean,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_tempo_marker_speed", {
    markerId,
    changesSpeed,
  });
}

/** «Desde aquí»: el tempo (cambia la velocidad del audio) y/o el tono
 * (transposición total en semitonos, sin cambiar la velocidad) que suenan
 * desde `startSeconds` (vista). Un solo paso de deshacer. */
export async function applySongChangesAt(
  startSeconds: number,
  changes: { bpm?: number | null; semitones?: number | null },
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("apply_song_changes_at", {
    startSeconds,
    bpm: changes.bpm ?? null,
    semitones: changes.semitones ?? null,
  });
}

/** Una canción del medley: secciones que suenan (ids de marca del original;
 * ausente = como está) y su transposición total (ausente = no se toca). */
export type MedleySongInput = {
  regionId: string;
  sectionMarkerIds?: string[] | null;
  transposeSemitones?: number | null;
};

export type MedleyInput = {
  name: string;
  songs: MedleySongInput[];
  /** Tempo con el que arranca cada canción; ausente = cada una el suyo. */
  targetBpm?: number | null;
  /** Quitar los huecos entre canciones (por defecto, sí). */
  closeGaps?: boolean;
  /** Fundido entre canciones en segundos; ausente = no se toca, 0 = ninguno. */
  crossfadeSeconds?: number | null;
  /** Crossfade con solape en segundos; ausente = no se toca, 0 = quitarlo. */
  overlapSeconds?: number | null;
};

/** «Tempo del clic y la rejilla desde aquí»: marca de tempo que mueve la
 * cuadrícula, el clic y la voz guía sin cambiar nunca la velocidad del audio. */
export async function setSongClickTempoAt(startSeconds: number, bpm: number): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_click_tempo_at", { startSeconds, bpm });
}

/** Audio de la biblioteca que ninguna canción usa («Limpiar datos»). */
export type UnusedLibraryAsset = { filePath: string; sizeBytes: number };

export async function listUnusedLibraryAssets(): Promise<UnusedLibraryAsset[]> {
  return invokeCommand<UnusedLibraryAsset[]>("list_unused_library_assets");
}

/** Borra el audio sin usar de `filePaths` (lo que siga sin usarse). */
export async function deleteUnusedLibraryAssets(
  filePaths: string[],
): Promise<{ deleted: number; freedBytes: number }> {
  return invokeCommand<{ deleted: number; freedBytes: number }>("delete_unused_library_assets", { filePaths });
}

/** Las secciones de una canción, sin capturar ni cambiar nada (asistente de
 * medley). */
export async function getSongSectionsPreview(regionId: string): Promise<StructureSectionSummary[]> {
  return invokeCommand<StructureSectionSummary[]>("get_song_sections_preview", { regionId });
}

/** Crea o rehace un medley: secciones, orden, tonos y tempo, en un solo paso
 * de deshacer. Las canciones del medley suenan de corrido. */
export async function createMedley(plan: MedleyInput): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_medley", {
    plan: {
      name: plan.name,
      songs: plan.songs.map((song) => ({
        regionId: song.regionId,
        sectionMarkerIds: song.sectionMarkerIds ?? null,
        transposeSemitones: song.transposeSemitones ?? null,
      })),
      targetBpm: plan.targetBpm ?? null,
      closeGaps: plan.closeGaps ?? true,
      crossfadeSeconds: plan.crossfadeSeconds ?? null,
      overlapSeconds: plan.overlapSeconds ?? null,
    },
  });
}

/** Crossfade real de una canción con la anterior de su medley (0/null lo quita).
 * La entrante pasa a empezar `seconds` antes. Un paso de deshacer. */
export async function setSongCrossfade(regionId: string, seconds: number | null): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_crossfade", { regionId, seconds });
}

/** Qué pasa en la unión antes de `regionId` (Setlist): parar (parte el
 * medley), seguir (medley pegado) o crossfade de `seconds`. Un deshacer. */
export type SongJunctionMode = "stop" | "medley" | "crossfade";

export async function setSongJunction(
  regionId: string,
  mode: SongJunctionMode,
  seconds: number | null = null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_junction", { regionId, mode, seconds });
}

/** Forma del crossfade de una canción con la anterior (curva y punto de cruce, 0,25 a 0,75). */
export async function setSongCrossfadeShape(
  regionId: string,
  curve: CrossfadeCurve,
  crossing: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_crossfade_shape", { regionId, curve, crossing });
}

/** Fundido entre dos canciones seguidas de un medley (0 = quitarlo). Un paso
 * de deshacer. Sin solape: baja la saliente y sube la entrante. */
export async function setSongTransitionFade(
  fromRegionId: string,
  toRegionId: string,
  seconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_transition_fade", {
    fromRegionId,
    toRegionId,
    seconds,
  });
}

/** Pone (o quita, con `null`) el medley de varias canciones. */
export async function setSongsMedley(regionIds: string[], name: string | null): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_songs_medley", { regionIds, name });
}

/** Tempo, compás y escala de la GRABACIÓN de una canción (diálogo «Datos de
 * la canción»), en un solo paso de deshacer. Un campo ausente no se toca;
 * `key: null` deja la canción sin escala. */
export async function setSongRegionInfo(
  regionId: string,
  info: { bpm?: number | null; signature?: string | null; key?: string | null },
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_region_info", {
    regionId,
    bpm: info.bpm ?? null,
    signature: info.signature ?? null,
    key: info.key ?? null,
    setKey: "key" in info,
  });
}

/** Cambia los semitonos y/o la posición (vista) de un cambio de tono. */
export async function updateSongPitchChange(
  changeId: string,
  changes: { semitones?: number | null; startSeconds?: number | null },
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_pitch_change", {
    changeId,
    semitones: changes.semitones ?? null,
    startSeconds: changes.startSeconds ?? null,
  });
}

/** Borra un cambio de tono audible. */
export async function deleteSongPitchChange(changeId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_song_pitch_change", { changeId });
}

/** Mueve un punto de velocidad a `startSeconds` (vista) dentro de su canción
 * y, con `bpm`, le pone ese tempo: un solo paso de deshacer. */
export async function moveSongSpeedPoint(
  markerId: string,
  startSeconds: number,
  bpm?: number | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_song_speed_point", {
    markerId,
    startSeconds,
    bpm: bpm ?? null,
  });
}

export async function deleteSongTempoMarker(markerId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_song_tempo_marker", { markerId });
}

export async function updateSongTimeSignature(signature: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_time_signature", { signature });
}

export async function upsertSongTimeSignatureMarker(
  startSeconds: number,
  signature: string,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("upsert_song_time_signature_marker", {
    startSeconds,
    signature,
  });
}

export async function deleteSongTimeSignatureMarker(markerId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_song_time_signature_marker", { markerId });
}

// Drive a dialog-backed project command that does its heavy work on a Rust
// worker thread (so the macOS main run loop stays responsive) and reports the
// result via the `project:load-complete` event. The `start_*` command returns
// `false` if the user cancels the native dialog — in that case no event fires,
// so resolve to null without waiting. Otherwise we await the completion event.
async function runProjectLoadCommand(
  startCommand: string,
  args?: Record<string, unknown>,
): Promise<TransportSnapshot | null> {
  let dispose: (() => void) | null = null;
  const clearListener = () => {
    const unlisten: (() => void) | null = dispose;
    dispose = null;
    if (unlisten) {
      unlisten();
    }
  };
  const completion = new Promise<TransportSnapshot | null>((resolve, reject) => {
    void listenToProjectLoadComplete((event) => {
      clearListener();
      if (event.error) {
        reportJobFinished(startCommand, args, { ok: false, error: event.error });
        reject(new Error(event.error));
        return;
      }
      reportJobFinished(startCommand, args, { ok: true, result: true });
      resolve(event.snapshot);
    }).then((unlisten) => {
      dispose = unlisten;
    }, reject);
  });

  try {
    const started = await invokeCommand<boolean>(startCommand, args);
    if (!started) {
      clearListener();
      return null;
    }
    return await completion;
  } catch (error) {
    clearListener();
    throw error;
  }
}

export async function openProject(): Promise<TransportSnapshot | null> {
  await appendPickerDiagnostic(
    `openProject requested; ios=${isIOSApp}; mobile=${isMobileApp}; platform=${navigator.platform ?? "unknown"}`,
  );
  return runProjectLoadCommand("start_open_project_from_dialog");
}

/**
 * Create a session by name, without a native save dialog. When `parentDir` is
 * given the session folder is placed there (the "choose where to save" flow);
 * otherwise it lands in the default songs folder. Android landing flow (rfd
 * has no Android backend); works anywhere.
 */
export async function createSongNamed(
  name: string,
  parentDir?: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_create_song_named_at", {
    name,
    parentDir: parentDir ?? null,
  });
}

/**
 * Ask the user where to save a new session named `name` and return the picked
 * parent directory as a real filesystem path (or `null` if cancelled). On
 * Android this is the system "save as" dialog (the dialog plugin has no folder
 * chooser there); the suggested file name is derived from `name`. Rejects when
 * the pick is a location that doesn't map to a real path (a cloud root or the
 * Downloads shortcut).
 */
export async function pickSessionFolder(name: string): Promise<string | null> {
  await appendPickerDiagnostic(
    `pickSessionFolder requested; ios=${isIOSApp}; mobile=${isMobileApp}; platform=${navigator.platform ?? "unknown"}`,
  );
  return invokeCommand<string | null>("pick_session_folder", { name });
}

/** One session folder found in the default songs directory. */
export interface DefaultSessionSummary {
  name: string;
  songFile: string;
  modifiedMs: number | null;
}

/**
 * List the sessions in the default songs folder, most recently modified
 * first. The Android landing screen offers these instead of an "open file"
 * dialog.
 */
export async function listDefaultSessions(): Promise<DefaultSessionSummary[]> {
  return invokeCommand<DefaultSessionSummary[]>("list_default_sessions");
}

/**
 * Delete a session — project file, audio and caches — from the device.
 *
 * Only the mobile landing offers this: a phone has no usable file manager, so
 * a session imported by mistake was otherwise impossible to remove. The
 * backend refuses the session that is currently open, and on Android refuses
 * anything outside the app's own songs folders.
 */
/** True if the session folder was deleted; false if it was no longer on the
 * device (then only the recents entry should go, and the user be told so). */
export async function deleteSessionAt(songFile: string): Promise<boolean> {
  return invokeCommand<boolean>("delete_session_at", { songFile });
}

/**
 * Copy the bundled demo song into the device's songs folder and return the
 * new `.ltsession` path.
 *
 * The caller opens it with `openProjectFromPath`, exactly as it would any
 * session the landing lists: the demo gets no loading path of its own, so it
 * cannot drift away from the real one.
 *
 * Mobile only. Desktop ships no `resources/demo`, and the backend answers with
 * a plain message rather than pretending to succeed.
 */
export async function openDemoSession(): Promise<string> {
  return invokeCommand<string>("open_demo_session");
}

/**
 * Is this `.ltsession` the bundled demo?
 *
 * Se usa para NO apuntarla en «Recientes»: es material de ejemplo, no una
 * sesión del usuario. El backend la reconoce por una marca dentro de su
 * carpeta, así que la respuesta aguanta que el usuario la renombre.
 *
 * Fuera de Tauri (tests de jsdom, previsualización web) responde `false`: sin
 * backend no hay demo que esconder, y el fallo seguro es apuntar de más.
 */
export async function isDemoSession(
  sessionFilePath: string,
): Promise<boolean> {
  if (!isTauriApp || !sessionFilePath) {
    return false;
  }
  try {
    return await invokeCommand<boolean>("is_demo_session", {
      sessionFilePath,
    });
  } catch {
    return false;
  }
}

/** Open a session whose `.ltsession` path is already known (Android landing). */
export async function openProjectFromPath(
  songFile: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_open_project_from_path", { songFile });
}

// Native picker + import. Without `insertAtSeconds` the song lands at the
// playhead (file menu); the compact and setlist views pass their own offset.
export async function pickAndImportSong(
  insertAtSeconds?: number,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand(
    "start_pick_and_import_song_from_dialog",
    insertAtSeconds === undefined ? undefined : { insertAtSeconds },
  );
}

export async function pickAndImportExternalProject(): Promise<SongPackageImportResponse | null> {
  return invokeCommand<SongPackageImportResponse | null>(
    "pick_and_import_external_project_from_dialog",
  );
}

/**
 * Mobile only: the native picker for a Reaper/Ableton project. iOS asks for the
 * project FOLDER (so the audio next to it stays readable) and answers with the
 * `.als`/`.rpp` found inside; Android asks for the file. Null when cancelled.
 * The import itself is `importExternalProjectFromPathWithProgress`.
 */
export async function pickExternalProjectPath(): Promise<string | null> {
  return invokeCommand<string | null>("pick_external_project_path");
}

export async function pickAndImportExternalProjectIntoSession(): Promise<SongPackageImportResponse | null> {
  return invokeCommand<SongPackageImportResponse | null>(
    "pick_and_import_external_project_into_session_from_dialog",
  );
}

// Path-based package import used by the compact view and the timeline drop of a
// .ltpkg from the file explorer. Routes through the SAME progress-emitting
// worker flow as pickAndImportSong (start_import_song_package_from_path →
// import_package_off_lock), which decompresses the package OFF the session lock
// so a large package doesn't freeze the UI, then merges under the lock. These
// entry points show real percent + source progress instead of a frozen overlay.
// Returns the snapshot once the backend has finished decoding; callers refresh
// the library separately.
export async function importSongPackageFromPathWithProgress(
  packagePath: string,
  insertAtSeconds: number,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_import_song_package_from_path", {
    packagePath,
    insertAtSeconds,
  });
}

// Path-based external project (.rpp/.als) import for the timeline OS-drag.
// Same progress-emitting worker flow as the .ltpkg path import. The dropped
// project lands at `insertAtSeconds` unless that would overlap an existing
// song, in which case the backend appends it after the setlist.
export async function importExternalProjectFromPathWithProgress(
  projectPath: string,
  insertAtSeconds: number,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_import_external_project_from_path", {
    projectPath,
    insertAtSeconds,
  });
}

// Mirrors `runProjectLoadCommand`: the native dialog opens on the macOS main
// thread, the heavy import runs on a Rust worker thread, and the result arrives
// via the `library:import-complete` event so the window never freezes. The
// `start_*` command returns `false` when the user cancels the dialog — no event
// fires then, so we resolve to null without waiting.
export async function importLibraryAssetsFromDialog(): Promise<LibraryAssetSummary[] | null> {
  let dispose: (() => void) | null = null;
  const clearListener = () => {
    const unlisten: (() => void) | null = dispose;
    dispose = null;
    if (unlisten) {
      unlisten();
    }
  };
  const completion = new Promise<LibraryAssetSummary[] | null>((resolve, reject) => {
    void listenToLibraryImportComplete((event) => {
      clearListener();
      const job = "start_import_library_assets_from_dialog";
      if (event.error) {
        reportJobFinished(job, undefined, { ok: false, error: event.error });
        reject(new Error(event.error));
        return;
      }
      reportJobFinished(job, undefined, { ok: true, result: { skipped: event.skipped ?? [] } });
      resolve(event.assets);
    }).then((unlisten) => {
      dispose = unlisten;
    }, reject);
  });

  try {
    const started = await invokeCommand<boolean>("start_import_library_assets_from_dialog");
    if (!started) {
      clearListener();
      return null;
    }
    return await completion;
  } catch (error) {
    clearListener();
    throw error;
  }
}

/** Open the native audio dialog and return the picked file paths WITHOUT
 * importing. The caller then shows per-file "analyzing" placeholders and runs
 * the shared import pipeline via importAudioFilesFromPaths. Empty = cancelled. */
export async function pickLibraryFiles(): Promise<string[]> {
  return invokeCommand<string[]>("pick_library_files");
}

export async function importAudioFilesFromBytes(
  files: AudioFileImportPayload[],
): Promise<LibraryImportResult> {
  return invokeCommand<LibraryImportResult>("import_audio_files_from_bytes", { files });
}

export async function importAudioFilesFromPaths(
  files: AudioFilePathImportPayload[],
): Promise<LibraryImportResult> {
  return invokeCommand<LibraryImportResult>("import_audio_files_from_paths", { files });
}

/**
 * Mobile: consume files staged by pickFilesForImport. They are
 * MOVED into the session's audio/ folder (relative-path registration, like
 * the bytes import) instead of referencing the ephemeral staged path.
 */
/** Android: what the SAF picker returned, without importing anything yet.
 * Empty `fileNames` means the user cancelled. */
export type PickedAudioBatch = {
  batchId: string;
  fileNames: string[];
};

/**
 * Android: open the SAF picker and return the picked documents' NAMES.
 *
 * First half of the two-step library import. The documents themselves stay in
 * the backend; the names come across so the library can show a placeholder per
 * file while the copy runs, and `importPickedLibraryAudio` claims the batch.
 */
export async function pickLibraryAudioDocuments(): Promise<PickedAudioBatch> {
  return invokeCommand<PickedAudioBatch>("pick_library_audio_documents");
}

/** A picked file: its name and a private copy the backend can read. */
export type PickedImportFile = { name: string; path: string };

/**
 * Mobile: the system's document picker (iOS Files, Android documents) for pads,
 * drum sounds, cues and missing files. Private copies, empty when cancelled.
 * `audioOnly` greys out photos and videos on Android; iOS never offers them.
 */
export async function pickFilesForImport(
  multiple: boolean,
  audioOnly: boolean,
): Promise<PickedImportFile[]> {
  return invokeCommand<PickedImportFile[]>("pick_files_for_import", { multiple, audioOnly });
}

/** Android: import the batch a previous `pickLibraryAudioDocuments` parked. */
export async function importPickedLibraryAudio(
  batchId: string,
): Promise<LibraryImportResult> {
  return invokeCommand<LibraryImportResult>("import_picked_library_audio", {
    batchId,
  });
}

export async function importStagedAudioFiles(
  files: AudioFilePathImportPayload[],
): Promise<LibraryImportResult> {
  return invokeCommand<LibraryImportResult>("import_staged_audio_files", { files });
}

// Returns false if the user cancelled the save dialog (nothing was written).
// `suggestedName` (with extension) is what the dialog comes pre-filled with.
export async function exportRegionAsPackage(
  regionId: string,
  includeAudio = false,
  includeVideo = false,
  suggestedName?: string,
): Promise<boolean> {
  return invokeCommand<boolean>("export_region_as_package", {
    regionId,
    includeAudio,
    includeVideo,
    suggestedName,
  });
}

/**
 * Exporta una canción como paquete de REFERENCIA (`.ltpkg`): un WAV con su
 * mezcla más marcas, tempos, letra y MIDI. `false` si se cancela. Progreso por
 * `listenToSessionExportProgress`; cancelar con `cancelRenderSongAudio`.
 */
export async function exportReferencePackage(
  regionId: string,
  includeClick = false,
): Promise<boolean> {
  return invokeCommand<boolean>("export_reference_package", { regionId, includeClick });
}

/** Lo mismo para la sesión entera (`.ltset`): un WAV por canción. */
export async function exportReferenceSession(includeClick = false): Promise<boolean> {
  return invokeCommand<boolean>("export_reference_session", { includeClick });
}

/** Videos an export would carry (paso 12): one song, or the session (null). */
export async function getVideoExportPayload(regionId: string | null): Promise<VideoExportPayload> {
  return invokeCommand<VideoExportPayload>("video_export_payload", { regionId });
}

/**
 * Export a region (song) as a `.ltpkg` to an explicit path, bypassing the
 * native save dialog. Used by the E2E automation seam (which cannot pilot the
 * dialog); not called from production UI.
 */
export async function exportRegionAsPackageAt(
  regionId: string,
  writePath: string,
  includeAudio = false,
  includeVideo = false,
): Promise<boolean> {
  return invokeCommand<boolean>("export_region_as_package_at", {
    regionId,
    writePath,
    includeAudio,
    includeVideo,
  });
}

export type RenderSampleFormat = "pcm16" | "pcm24" | "float32";

/** File type of a render. FLAC and MP3 are encoded from the engine's WAV. */
export type RenderFileType = "wav" | "flac" | "mp3";

/** MP3 bitrates the render offers, in kbps (CBR). */
export const RENDER_MP3_BITRATES = [128, 192, 256, 320] as const;
export type RenderMp3Bitrate = (typeof RENDER_MP3_BITRATES)[number];

/** "Render audio" of one song (region). See commands/render.rs. */
export type RenderSongAudioRequest = {
  regionId: string;
  scope: "song" | "session" | "songs";
  trackIds: string[];
  /** "mix" = one file; "stems" = one file per track, delivered as a .zip. */
  mode: "mix" | "stems";
  /** Bit depth of a WAV or FLAC (a FLAC asked for float is saved 24-bit). */
  format: RenderSampleFormat;
  /** Omitted = WAV. */
  fileType?: RenderFileType;
  /** kbps of an MP3; omitted = 320. */
  mp3Bitrate?: RenderMp3Bitrate;
  /** null = the rate the engine is running at. */
  sampleRate: number | null;
  channels: 1 | 2;
  normalize: boolean;
  /** Apply track/folder volume and pan and the song master, as in playback. */
  applyMixer: boolean;
  includeMetronome: boolean;
  includeVoiceGuide: boolean;
  tracksPan: number;
  metronomePan: number;
  voiceGuidePan: number;
  /** File name without extension. */
  fileName: string;
  metronomeLabel: string;
  voiceGuideLabel: string;
  /**
   * Play the song's own automation into the render (jumps, mix changes,
   * scenes, click/guide changes, the pad). Song and per-song scopes only.
   */
  applyAutomation?: boolean;
  /** Stem name for the pad the automation turns on. */
  padLabel?: string;
};

export type RenderSongAudioResult = {
  /** false when the save dialog or the render was cancelled. */
  saved: boolean;
  cancelled: boolean;
  fileName: string | null;
  fileCount: number;
  /** Audio files that could not be read and were rendered as silence. */
  missingFiles: string[];
};

export type RenderAudioProgressEvent = {
  fraction: number;
  stage: "rendering" | "packing" | "done";
};

// Asks where to save, then renders. Resolves when the file is written (or
// with saved=false if the user cancelled). Progress arrives as events.
export async function renderSongAudio(
  request: RenderSongAudioRequest,
): Promise<RenderSongAudioResult> {
  return invokeCommand<RenderSongAudioResult>("render_song_audio", { request });
}

export async function cancelRenderSongAudio(): Promise<void> {
  await invokeCommand<void>("cancel_render_song_audio");
}

export async function listenToRenderAudioProgress(
  handler: (event: RenderAudioProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<RenderAudioProgressEvent>("render-audio-progress", (event) => {
    handler(event.payload);
  });
}

/** "Nivelar canciones": measure songs as they reach the desk. See
 * commands/level_songs.rs. */
export type MeasureSongLoudnessRequest = {
  regionIds: string[];
  /** Audio tracks that count: the ones going to the PA, audible. */
  trackIds: string[];
};

export type SongLoudness = {
  regionId: string;
  /** false: nothing audible among the chosen tracks in this song. */
  hasSignal: boolean;
  integratedLufs: number;
  /** 90th percentile of the short-term (3 s) loudness: the loud parts. */
  loudLufs: number;
  loudnessRangeLu: number;
  /** Linear sample peak of the mix with the song master at unity. */
  samplePeak: number;
  /** Chosen tracks with audio inside this song. */
  tracksWithAudio: string[];
};

export type MeasureSongLoudnessResult = {
  cancelled: boolean;
  songs: SongLoudness[];
  missingFiles: string[];
};

export type LevelSongsProgressEvent = {
  fraction: number;
  /** Songs already measured: several are measured at once. */
  songsDone: number;
  songCount: number;
};

export async function measureSongLoudness(
  request: MeasureSongLoudnessRequest,
): Promise<MeasureSongLoudnessResult> {
  return invokeCommand<MeasureSongLoudnessResult>("measure_song_loudness", { request });
}

export async function cancelMeasureSongLoudness(): Promise<void> {
  await invokeCommand<void>("cancel_measure_song_loudness");
}

export async function listenToLevelSongsProgress(
  handler: (event: LevelSongsProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<LevelSongsProgressEvent>("level-songs-progress", (event) => {
    handler(event.payload);
  });
}

// "Analizar canción": tempo and meter from the song's click track, and the key
// from its harmonic tracks. See docs/plans/completed/song-analysis/. Positions in
// `segments` and `warnings` are seconds from the song start; the proposal's
// markers are absolute session seconds.

export type ClickWarningKind =
  | "noClick"
  | "noAccent"
  | "clickGap"
  | "variableTempo"
  | "irregularBar"
  | "compoundGuess"
  | "estimatedWithoutClick"
  | "uncertainTempo"
  | "unreliableClick"
  | "freeTempo"
  | "clickReadAsEighths"
  | "downbeatFromGuide"
  | "downbeatFromTempoChange";

export type KeyAnalysis = {
  /** Sharp spelling like the key picker ("Dm", "F#"); null: no pitched audio. */
  key: string | null;
  /** Correlation margin over the runner-up; below 0.1 it is a close call. */
  confidence: number;
  /** The runner-up, only when the call is close. */
  alternative: string | null;
  /** That close runner-up is the relative major/minor. */
  relativeDoubt: boolean;
  /** How far the band is from A = 440 Hz. */
  tuningCents: number;
  candidates: { key: string; score: number }[];
  /**
   * Where the song changes key, empty when it stays in one. `key` is then the
   * one that lasts longest. Seconds from the song start.
   */
  sections: { startSeconds: number; key: string }[];
};

export type ClickTempoSegment = {
  startSeconds: number;
  /** Quarter-note BPM, like the song's. */
  bpm: number;
  beatsPerBar: number;
  beatUnit: number;
  bars: number;
  /** A ramp from `bpm` to this across its bars. */
  endBpm?: number;
};

export type ClickAnalysis = {
  segments: ClickTempoSegment[];
  warnings: { seconds: number; kind: ClickWarningKind }[];
  beatCount: number;
  /** false: the click has no accent and the bar start is a guess. */
  downbeatKnown: boolean;
};

export type ProposedTempoMarker = {
  startSeconds: number;
  bpm: number;
  /** Ramps to the next marker's bpm (a ritardando, an accelerando). */
  ramp?: boolean;
};

export type ProposedSignatureMarker = {
  startSeconds: number;
  signature: string;
};

export type TempoProposal = {
  tempoMarkers: ProposedTempoMarker[];
  signatureMarkers: ProposedSignatureMarker[];
  currentBpm: number;
  currentSignature: string;
  /** The song already has exactly these markers. */
  unchanged: boolean;
  /**
   * Seconds the click's first downbeat falls after the song's start (the bar
   * lines sit at the start). Applying the tempo map moves the song's audio
   * this much earlier to put the click on them.
   */
  firstClickOffsetSeconds?: number;
};

/** The tempo map at one level of detail: its segments and its markers. */
export type TempoLevel = { segments: ClickTempoSegment[]; proposal: TempoProposal };

/**
 * One reading of the click. `proposal` follows the click bar by bar;
 * `simplified` gives a drifting passage one tempo; `initial` keeps only the
 * tempo the song starts at.
 */
export type TempoReading = {
  analysis: ClickAnalysis;
  proposal: TempoProposal;
  simplified: TempoLevel;
  initial: TempoLevel;
};

export type AnalyzeSongRequest = {
  regionId: string;
  /** The click track. Empty: the tempo comes from `musicTempoTrackIds`. */
  clickTrackIds: string[];
  /** No click: estimate the tempo from these tracks. Both empty: no tempo. */
  musicTempoTrackIds: string[];
  /** Empty: no key analysis. */
  keyTrackIds: string[];
  /** The guide (cue) track. Empty: no section analysis. */
  guideTrackIds: string[];
};

/** A section announcement on the guide track (seconds from `renderStartSeconds`). */
export type GuideAnnouncement = {
  startSeconds: number;
  endSeconds: number;
  group: number;
  /** A count said on its own: each number and where it starts. */
  countWords?: { number: number; startSeconds: number }[];
};

/**
 * The announcements that are the same recording said again. `labels` are the
 * markers it names, as voice-clip names (`verse_3`, `drums_in`);
 * `["count"]` for the count-in of the announcement before it (places
 * nothing) or `["spoken_count"]` for a count said on its own (a count marker
 * per number); empty when nothing was recognised and the user names the
 * group in the review.
 */
export type GuideGroup = {
  labels: string[];
  /** What speech recognition heard ("Verso 3, entra batería"), when it ran. */
  transcript: string | null;
  matchCost: number | null;
  /** Said with a count-in: a cue here starts a section and goes in the
   * section lane ("Toda la banda" + "tres, cuatro"). */
  countedIn?: boolean;
  occurrences: number;
  firstStartSeconds: number;
  firstEndSeconds: number;
};

export type GuideAnalysis = { announcements: GuideAnnouncement[]; groups: GuideGroup[] };

/** A section marker to write, in rendered-timeline seconds. */
export type SectionChange = {
  startSeconds: number;
  kind: MarkerKind;
  variant: number | null;
  name: string;
  /** "cue": a section kind sharing its spot with a section goes in the cue lane. */
  categoryOverride?: MarkerCategory | null;
};

export type AnalyzeSongResult = {
  cancelled: boolean;
  regionId: string;
  /** The song as recorded (stored seconds): where the tempo markers are. */
  regionStartSeconds: number;
  regionEndSeconds: number;
  /** The song's start as it plays (differs with warp/varispeed): the origin
   * of the guide's times. */
  renderStartSeconds: number;
  /** Seconds as it plays per second as recorded. */
  viewScale: number;
  tempo:
    | (TempoReading & {
        /** A click without accent read as eighths (÷2): one click in two is the
         * beat. Null when the click has an accent or the tempo is from the music. */
        asEighths: TempoReading | null;
      })
    | null;
  /** The key in the song's ORIGINAL key: the transpose is taken out. */
  key: {
    analysis: KeyAnalysis;
    currentKey: string | null;
    transposeSemitones: number;
  } | null;
  /** `speechRecognition`: the announcements were read by speech recognition,
   * not only matched against the app's voice clips. `speechUnavailable`: why
   * it did not although the model is there: "cpu" (this processor cannot run
   * it) or "crashed" (it failed and the voice clips read the guide). */
  guide: {
    analysis: GuideAnalysis;
    speechRecognition: boolean;
    speechUnavailable?: "cpu" | "crashed" | null;
  } | null;
  missingFiles: string[];
};

export async function analyzeSong(request: AnalyzeSongRequest): Promise<AnalyzeSongResult> {
  return invokeCommand<AnalyzeSongResult>("analyze_song", { request });
}

export type SpeechModelStatus = {
  /** Speech recognition is built for this platform (desktop today). */
  supported: boolean;
  downloaded: boolean;
  sizeBytes: number;
  /** Why it is not supported: "cpu" = this processor lacks AVX2/FMA/F16C. */
  unsupportedReason?: "cpu" | null;
};

export async function speechModelStatus(): Promise<SpeechModelStatus> {
  return invokeCommand<SpeechModelStatus>("speech_model_status");
}

/** Downloads the speech recognition model once (≈57 MB). */
export async function downloadSpeechModel(): Promise<SpeechModelStatus> {
  return invokeCommand<SpeechModelStatus>("download_speech_model");
}

export async function listenToSpeechModelProgress(
  handler: (event: { fraction: number }) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ fraction: number }>("speech-model-progress", (event) => {
    handler(event.payload);
  });
}

export async function cancelAnalyzeSong(): Promise<void> {
  await invokeCommand<void>("cancel_analyze_song");
}

/** Where "Analizar canción" is: bouncing the tracks, reading the tempo, the
 * key, or listening to the guide (`done` of `total` announcements). */
export type SongAnalysisProgress = {
  fraction: number;
  stage?: "render" | "tempo" | "key" | "guide" | "done";
  done?: number | null;
  total?: number | null;
};

export async function listenToSongAnalysisProgress(
  handler: (event: SongAnalysisProgress) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<SongAnalysisProgress>("song-analysis-progress", (event) => {
    handler(event.payload);
  });
}

/**
 * Applies the reviewed analysis as ONE undo step: `tempo` replaces the tempo
 * and meter markers inside the song, `key` sets its original key, `sections`
 * replaces its section and cue markers, `keyChanges` replaces its key changes
 * (view seconds). Null leaves that part alone.
 */
export async function applySongAnalysis(
  regionId: string,
  tempo: {
    tempoMarkers: ProposedTempoMarker[];
    signatureMarkers: ProposedSignatureMarker[];
  } | null,
  key: string | null,
  sections: SectionChange[] | null = null,
  keyChanges: KeyChangeInput[] | null = null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("apply_song_analysis", {
    regionId,
    tempo,
    key,
    keyChanges,
    sections,
  });
}

// Export the WHOLE session as a single portable .ltset (every region + library
// + automation + waveforms, and — in full mode — the clip audio). The "build it
// at home, open it at the venue" flow. The native save dialog runs on the Rust
// side; this resolves once the archive is written.
// Starts the whole-session export on a worker thread. Returns false if the user
// cancels the save dialog. Progress streams via `listenToSessionExportProgress`
// and ends with a terminal `done` event (carrying `error` on failure), so the
// caller registers that listener before awaiting this. `suggestedName` (with
// extension) is what the dialog comes pre-filled with.
export async function exportSessionPackage(
  includeAudio: boolean,
  prepared = false,
  includeVideo = false,
  suggestedName?: string,
): Promise<boolean> {
  return invokeCommand<boolean>("export_session_package", {
    includeAudio,
    prepared,
    includeVideo,
    suggestedName,
  });
}

/**
 * Export the whole session as a `.ltset` to an explicit path, bypassing the
 * native save dialog.
 *
 * Two callers: the E2E seam, which cannot pilot a dialog, and the cloud export,
 * which writes to a staging file before uploading. `prepared` is honoured
 * rather than hardcoded so the mode the user picked survives — an Optimized set
 * is several times larger, which matters a great deal over a network.
 */
export async function exportSessionPackageAt(
  writePath: string,
  includeAudio: boolean,
  prepared = false,
  includeVideo = false,
): Promise<boolean> {
  return invokeCommand<boolean>("export_session_package_at", {
    writePath,
    includeAudio,
    prepared,
    includeVideo,
  });
}

/**
 * Import a `.ltset` as a new session under an explicit target folder, bypassing
 * both native dialogs. Like the production import, it ends with a
 * `project:load-complete` event, so drive it through `runProjectLoadCommand`.
 * Used by the E2E automation seam; not called from production UI.
 */
export async function importSessionPackageAt(
  packagePath: string,
  targetSongDir: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("import_session_package_at", {
    packagePath,
    targetSongDir,
  });
}

// Import a .ltset as a brand-new session. The backend opens two dialogs (pick
// the .ltset, then choose where to save the new project folder), inflates it,
// and opens it — replacing whatever is loaded. Routes through the same
// progress-emitting worker flow as openProject so a large set doesn't freeze the
// UI. No session needs to be open first (wired to the empty-state landing too).
/**
 * Import a `.ltset` as a brand-new session.
 *
 * `packagePath` skips only the "pick the file" dialog — for a set already
 * fetched from the cloud, asking the user to locate a temp file would be
 * nonsense. Where the new session folder lands is still their choice, so that
 * dialog always runs.
 */
export async function importSessionPackage(
  packagePath?: string,
): Promise<TransportSnapshot | null> {
  return runProjectLoadCommand("start_import_session_package_from_dialog", {
    packagePath: packagePath ?? null,
  });
}

export async function importSongPackage(
  packagePath: string,
  insertAtSeconds: number,
): Promise<SongPackageImportResponse> {
  return invokeCommand<SongPackageImportResponse>("import_song_package", {
    packagePath,
    insertAtSeconds,
  });
}

/** Un audio que la sesión referencia y que no está en disco. */
export type MissingMediaEntry = {
  /** La ruta tal y como la guarda la sesión. Es la clave para volver a
   * enlazar con {@link resolveMissingFile}. */
  filePath: string;
  /** Dónde se esperaba encontrarlo, ya resuelto. */
  expectedPath: string;
  fileName: string;
  /** Las pistas que lo usan: sin esto, "falta bateria.wav" no dice qué se
   * queda mudo. */
  trackNames: string[];
  /** Cuántos clips lo usan. */
  clipCount: number;
  /** Las canciones que lo usan, en el orden de la sesión. Vacío si ningún
   * clip cae dentro de una canción. */
  songs: { id: string; name: string }[];
  /** Ficheros con el mismo nombre encontrados en carpetas conocidas.
   * **Propuestas**: nada se enlaza sin que el usuario lo confirme. */
  candidates: string[];
};

/**
 * Qué audio falta, quién lo usa y dónde podría estar.
 *
 * Barato: recorre los clips y mira el disco, sin abrir un fichero de audio.
 * Lista vacía cuando no falta nada, que es el caso normal.
 */
export async function getMissingMedia(): Promise<MissingMediaEntry[]> {
  return invokeCommand<MissingMediaEntry[]>("get_missing_media");
}

export async function resolveMissingFile(
  oldPath: string,
  newPath: string,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("resolve_missing_file", { oldPath, newPath });
}

/** Lo que hizo «Buscar en una carpeta». */
export type FolderRelinkResult = {
  /** La sesión tras volver a enlazar; `null` si no se encontró nada. */
  snapshot: TransportSnapshot | null;
  relinked: number;
  /** Con varios candidatos igual de buenos: siguen en la lista. */
  ambiguous: number;
  missingBefore: number;
};

/**
 * Busca todo lo que falta dentro de `folder` y sus subcarpetas y lo vuelve a
 * enlazar de una vez (una sola edición, un solo deshacer). Lo dudoso no se
 * enlaza: se queda en la lista con sus candidatos. Con `songId`, solo lo que
 * falta en esa canción (la carpeta de la canción desempata los nombres que se
 * repiten en todo el repertorio).
 */
export async function relinkMissingFromFolder(
  folder: string,
  songId: string | null = null,
): Promise<FolderRelinkResult> {
  return invokeCommand<FolderRelinkResult>("relink_missing_from_folder", {
    folder,
    songId,
  });
}

/** What "Recopilar archivos en la sesión" would copy into the session folder. */
export type CollectFilesSummary = {
  audioCount: number;
  videoCount: number;
  totalBytes: number;
  /** External files the session references that are not on disk now. */
  missingCount: number;
  /** Free space on the session's volume; null when it cannot be measured. */
  freeBytes: number | null;
};

export type CollectFilesProgressEvent = {
  percent: number;
  copiedFiles: number;
  totalFiles: number;
  done: boolean;
  cancelled: boolean;
  error: string | null;
  /** On the terminal event of a run that repointed the session. */
  snapshot: TransportSnapshot | null;
  skippedFiles: number;
};

export async function getCollectFilesSummary(): Promise<CollectFilesSummary> {
  return invokeCommand<CollectFilesSummary>("get_collect_files_summary");
}

/**
 * Copy the session's external audio and video into its folder and repoint the
 * session at the copies. Resolves once started; progress and the result come
 * through {@link listenToCollectFilesProgress}, ending with `done`.
 */
export async function startCollectFilesIntoSession(): Promise<void> {
  await invokeCommand<void>("start_collect_files_into_session");
}

export async function cancelCollectFiles(): Promise<void> {
  await invokeCommand<void>("cancel_collect_files");
}

export async function listenToCollectFilesProgress(
  handler: (event: CollectFilesProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<CollectFilesProgressEvent>("session:collect-progress", (event) => {
    handler(event.payload);
  });
}

/** Quitar de la sesión un fichero que falta: sus clips y su entrada de la
 * biblioteca, en un solo paso de deshacer. */
export async function removeMissingFile(filePath: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("remove_missing_file", { filePath });
}

export async function deleteLibraryAsset(filePath: string): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("delete_library_asset", { filePath });
}

/**
 * Undo a library import whose timeline placement was rejected. Removes the
 * manifest entries only — the audio files themselves are never deleted, and
 * assets already referenced by a clip are kept.
 */
export async function forgetLibraryAssets(
  filePaths: string[],
): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("forget_library_assets", {
    filePaths,
  });
}

export async function moveLibraryAsset(
  filePath: string,
  newFolderPath: string | null,
): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("move_library_asset", {
    filePath,
    newFolderPath,
  });
}

export async function createLibraryFolder(folderPath: string): Promise<string[]> {
  return invokeCommand<string[]>("create_library_folder", { folderPath });
}

export async function renameLibraryFolder(
  oldFolderPath: string,
  newFolderPath: string,
): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("rename_library_folder", {
    oldFolderPath,
    newFolderPath,
  });
}

export async function deleteLibraryFolder(folderPath: string): Promise<LibraryAssetSummary[]> {
  return invokeCommand<LibraryAssetSummary[]>("delete_library_folder", { folderPath });
}

export async function playTransport(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("play_transport");
}

export async function pauseTransport(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("pause_transport");
}

export async function stopTransport(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("stop_transport");
}

/**
 * «Fade out y parar»: fade the playing song out over the configured
 * `fadeOutStopSeconds`, then pause or stop. Calling it again during the fade stops at
 * once. A no-op unless playing.
 */
export type LibraryDirEntry = {
  name: string;
  path: string;
  kind: "folder" | "audio" | "video" | "package";
};

/** One level of a disk folder for the folder library: subfolders first, then
 * the files the app can use. Rejects when the folder is gone. */
export async function listLibraryDir(path: string): Promise<LibraryDirEntry[]> {
  return invokeCommand<LibraryDirEntry[]>("list_library_dir", { path });
}

export type LibraryFolderAudio = {
  paths: string[];
  /** Too much audio for one song: `paths` stops at the limit. */
  truncated: boolean;
};

/** The audio of a folder added as a song. Looks into subfolders, down to the
 * first level that has audio in each (the stems of a Reaper project live in
 * `Media/`). Rejects when the folder is gone. */
export async function listLibraryFolderAudio(path: string): Promise<LibraryFolderAudio> {
  return invokeCommand<LibraryFolderAudio>("list_library_folder_audio", { path });
}

/** Ask the user for a disk folder to add to the folder library. `null` =
 * cancelled. */
export async function pickLibraryPlace(): Promise<string | null> {
  return invokeCommand<string | null>("pick_library_place");
}

/** A place was removed from the folder library. Android releases the
 * persistable permission of its tree; elsewhere this does nothing. */
export async function forgetLibraryPlace(path: string): Promise<void> {
  return invokeCommand<void>("forget_library_place", { path });
}

export async function fadeOutAndStop(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("fade_out_and_stop");
}

export async function seekTransport(positionSeconds: number): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("seek_transport", { positionSeconds });
}

export async function prewarmTimelineSeek(positionSeconds: number): Promise<void> {
  await invokeCommand("prewarm_timeline_seek", { positionSeconds });
}

export async function scheduleMarkerJump(
  targetMarkerId: string,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("schedule_marker_jump", {
    targetMarkerId,
  });
}

export async function scheduleRegionJump(
  targetRegionId: string,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("schedule_region_jump", {
    targetRegionId,
  });
}

export async function cancelMarkerJump(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("cancel_marker_jump");
}

export async function toggleVamp(
  mode: AppSettings["vampMode"],
  bars?: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("toggle_vamp", {
    mode,
    bars,
  });
}

export async function moveClip(
  clipId: string,
  timelineStartSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_clip", { clipId, timelineStartSeconds });
}

export async function moveClipLive(
  clipId: string,
  timelineStartSeconds: number,
): Promise<void> {
  await invokeCommand("move_clip_live", { clipId, timelineStartSeconds });
}

export type ClipMoveRequest = {
  clipId: string;
  timelineStartSeconds: number;
  /**
   * Optional destination track. When set, the batch move also reassigns the
   * clip to this track (dragging a clip vertically onto another lane). Omit to
   * keep the clip on its current track. The target must not be a folder track.
   */
  targetTrackId?: string;
};

export async function moveClipsBatch(
  moves: ClipMoveRequest[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_clips_batch", { moves });
}

export async function moveClipsLiveBatch(
  moves: ClipMoveRequest[],
): Promise<void> {
  await invokeCommand("move_clips_live_batch", { moves });
}

export async function deleteClip(clipId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_clip", { clipId });
}

/**
 * Batched clip deletion. Removes every id in `clipIds` in one engine
 * sync + one history entry + one snapshot round-trip. Use this when
 * the UI has a multi-selection of clips to delete — a loop of
 * `deleteClip` would otherwise re-sync the whole engine and re-render
 * the timeline once per clip, which feels sluggish on big selections.
 */
export async function deleteClips(clipIds: string[]): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_clips", { clipIds });
}

export async function updateClipWindow(
  clipId: string,
  timelineStartSeconds: number,
  sourceStartSeconds: number,
  durationSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_clip_window", {
    clipId,
    timelineStartSeconds,
    sourceStartSeconds,
    durationSeconds,
  });
}

export async function updateClipColor(
  clipId: string,
  color: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_clip_color", { clipId, color });
}

/** Curvas que cambia `updateClipFades`; ausente o `null` = no tocar. */
export type ClipFadeCurves = {
  fadeInCurve?: { x: number; y: number } | null;
  fadeOutCurve?: { x: number; y: number } | null;
};

/**
 * Fades de varios clips en un solo paso de deshacer. `null` deja ese valor como
 * está; una duración de 0 quita el fade. El backend recorta cada fade a su
 * clip y cada curva a -1..1.
 */
export async function updateClipFades(
  clipIds: string[],
  fadeInSeconds: number | null,
  fadeOutSeconds: number | null,
  curves: ClipFadeCurves = {},
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_clip_fades", {
    clipIds,
    fadeInSeconds,
    fadeOutSeconds,
    fadeInCurve: curves.fadeInCurve ?? null,
    fadeOutCurve: curves.fadeOutCurve ?? null,
  });
}

/** Volumen de varios clips (ganancia lineal, 1 = 0 dB) en un solo paso de
 * deshacer. Se multiplica con el de la pista. */
export async function updateClipGain(clipIds: string[], gain: number): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_clip_gain", { clipIds, gain });
}

export async function duplicateClip(
  clipId: string,
  timelineStartSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("duplicate_clip", { clipId, timelineStartSeconds });
}

export async function duplicateClips(
  /** `targetTrackId`: put the copy on another track (Alt/Option+drag). */
  placements: Array<{ clipId: string; timelineStartSeconds: number; targetTrackId?: string }>,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("duplicate_clips", { placements });
}

export async function splitClip(
  clipId: string,
  splitSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("split_clip", { clipId, splitSeconds });
}

/**
 * Batched split for a multi-selection. Splits every clip in `clipIds`
 * whose timeline span contains `splitSeconds`; clips that don't contain
 * the cursor are left untouched. One persisted snapshot, one history
 * entry. Backend is the authority on which clips actually qualify.
 */
export async function splitClips(
  clipIds: string[],
  splitSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("split_clips", {
    clipIds,
    splitSeconds,
  });
}

export async function createSongRegion(
  startSeconds: number,
  endSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_song_region", { startSeconds, endSeconds });
}

/**
 * Append an empty song (region) to the project. Backs the compact view's
 * "+ Nueva canción" button. The new song is placed one bar after the last
 * existing song's end (or at the timeline start when the project has no
 * songs yet) and is itself one bar wide so it shows up in the DAW view.
 * It resizes to fit when the user drops the first clip into it.
 *
 * `template` lays the song out from a song template (`"builtin:band"` or a
 * `.lttemplate` path); without it the default template in Settings applies.
 */
export async function createEmptySong(
  name?: string,
  template?: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_empty_song", {
    name: name ?? null,
    template: template ?? null,
  });
}

export async function updateSongRegion(
  regionId: string,
  name: string,
  startSeconds: number,
  endSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region", {
    regionId,
    name,
    startSeconds,
    endSeconds,
  });
}

/**
 * Atomically translate a song region by `deltaSeconds`. Moves the region
 * AND every clip / tempo marker / section marker / time-signature
 * marker that lived inside it by the same offset, in a single backend
 * transaction (one snapshot, one undo entry). Backend rejects the move
 * if the new range would collide with a neighbouring region.
 */
export async function moveSongRegion(
  regionId: string,
  deltaSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_song_region", {
    regionId,
    deltaSeconds,
  });
}

/**
 * Move a song to position `targetIndex` of the song list (0 = first), the
 * way the compact and live views reorder. The backend relays every song in
 * the new order — each one carrying its clips and markers — keeping the gaps
 * between list positions. One snapshot, one undo entry.
 */
export async function reorderSongRegion(
  regionId: string,
  targetIndex: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("reorder_song_region", {
    regionId,
    targetIndex,
  });
}

/** A capture warning. `offBeatSection` carries the nearest downbeat (view
 * seconds) so the UI can offer to snap the marker. */
export type StructureWarning = {
  kind: "offBeatSection" | "midiClipCrossesSection" | "editedBlockTrimmed";
  markerId: string;
  clipId: string | null;
  suggestedStartSeconds: number | null;
};

/** Blocks a recapture dropped from an arrangement because their section is
 * gone. */
export type DroppedArrangementBlocks = {
  arrangementId: string;
  arrangementName: string;
  sectionNames: string[];
  /** Of `sectionNames`, those with an edited block (its own changes are lost). */
  editedSectionNames?: string[];
  arrangementRemoved: boolean;
};

/** Response of every song-arrangement command. */
export type SongStructureResult = {
  snapshot: TransportSnapshot;
  warnings: StructureWarning[];
  droppedBlocks: DroppedArrangementBlocks[];
};

/** An arrangement as the backend stores it. */
export type ArrangementInput = {
  id: string;
  name: string;
  blocks: { id: string; sectionMarkerId: string }[];
};

/** Capture the song's original (content, sections, tempo, cues) as it is on
 * the timeline now. Recaptures if one exists and no arrangement is applied. */
export async function captureSongStructure(regionId: string): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("capture_song_structure", { regionId });
}

/** Create or update an arrangement. With `apply` it is also written on the
 * timeline, in the same undo step. */
export async function saveSongArrangement(
  regionId: string,
  arrangement: ArrangementInput,
  apply: boolean,
): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("save_song_arrangement", {
    regionId,
    arrangement,
    apply,
  });
}

export async function deleteSongArrangement(
  regionId: string,
  arrangementId: string,
): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("delete_song_arrangement", {
    regionId,
    arrangementId,
  });
}

/** «Reset to the original»: an edited block follows its section again. */
export async function resetArrangementBlock(
  regionId: string,
  arrangementId: string,
  blockId: string,
): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("reset_arrangement_block", {
    regionId,
    arrangementId,
    blockId,
  });
}

/** Apply a saved arrangement, or `null` to go back to the original. */
export async function applySongArrangement(
  regionId: string,
  arrangementId: string | null,
): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("apply_song_arrangement", {
    regionId,
    arrangementId,
  });
}

/** Go back to the original and forget it and its arrangements. */
export async function discardSongStructure(regionId: string): Promise<SongStructureResult> {
  return invokeCommand<SongStructureResult>("discard_song_structure", { regionId });
}

export async function updateSongRegionTranspose(
  regionId: string,
  transposeSemitones: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_transpose", {
    regionId,
    transposeSemitones,
  });
}

/**
 * Toggle warp on a region and/or set its source BPM. `warpEnabled = true`
 * requires a finite `warpSourceBpm` between 20 and 300; when disabling warp
 * pass `null` to leave the previously-configured source BPM untouched.
 */
export async function updateSongRegionWarp(
  regionId: string,
  warpEnabled: boolean,
  warpSourceBpm: number | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_warp", {
    regionId,
    warpEnabled,
    warpSourceBpm,
  });
}

/**
 * Speed a whole song up or down to `bpm` (tempo at its start) without
 * changing its pitch. Turns warp on in the same step when it was off, and
 * scales every tempo marker inside the song by the same factor.
 */
export async function setSongRegionTempo(
  regionId: string,
  bpm: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_song_region_tempo", {
    regionId,
    bpm,
  });
}

/** Clip volume while its fader moves: heard at once, nothing is saved. Call
 * `updateClipGain` on release to keep it (one undo step). */
export async function updateLiveClipGain(clipIds: string[], gain: number): Promise<void> {
  return invokeCommand<void>("update_live_clip_gain", { clipIds, gain });
}

/**
 * Realtime stream of region master gain during a slider drag. Bridge-only:
 * the engine receives the new value but the model is not written and no
 * snapshot is returned. Call `updateSongRegionMasterGain` on pointer-up to
 * commit the value (writes model, records undo, returns snapshot).
 */
export async function updateLiveRegionMasterGain(
  regionId: string,
  masterGain: number,
): Promise<void> {
  return invokeCommand<void>("update_live_region_master_gain", {
    regionId,
    masterGain,
  });
}

/**
 * Set how the voice guide counts into this song's sections; `null` puts the
 * song back on the global setting. Records undo and returns the new snapshot.
 */
export async function updateSongRegionVoiceGuideCountStyle(
  regionId: string,
  countStyle: VoiceGuideCountStyle | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>(
    "update_song_region_voice_guide_count_style",
    { regionId, countStyle },
  );
}

/**
 * Set a song's fade in / fade out, in seconds (0 = none). Each is capped at the
 * song's length. Records undo and returns the new snapshot.
 */
export async function updateSongRegionFades(
  regionId: string,
  fadeInSeconds: number,
  fadeOutSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_fades", {
    regionId,
    fadeInSeconds,
    fadeOutSeconds,
  });
}

/**
 * Commit the master fader gain for a song region. `masterGain` is a linear
 * multiplier: 1.0 means unity, 0.0 means silent. Must be finite and >= 0.
 */
export async function updateSongRegionMasterGain(
  regionId: string,
  masterGain: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_master_gain", {
    regionId,
    masterGain,
  });
}

/** Several song masters in one edit: a single undo restores them all. */
export async function updateSongRegionMasterGains(
  gains: { regionId: string; masterGain: number }[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_song_region_master_gains", {
    gains,
  });
}

export async function deleteSongRegion(regionId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_song_region", { regionId });
}

export async function splitSongRegion(
  regionId: string,
  splitSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("split_song_region", {
    regionId,
    splitSeconds,
  });
}

export async function upsertMidiClip(
  clip: MidiClipSummary,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("upsert_midi_clip", { clip });
}

export async function deleteMidiClip(clipId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_midi_clip", { clipId });
}

export async function moveMidiClip(
  clipId: string,
  timelineStartSeconds: number,
  targetTrackId: string | null = null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_midi_clip", {
    clipId,
    timelineStartSeconds,
    targetTrackId,
  });
}

/**
 * Set a MIDI track's routing. `port` of null routes it to the app-wide output
 * device; `channel` is the 1-16 default every event on the track inherits.
 */
export async function setMidiTrackRouting(
  trackId: string,
  port: string | null,
  channel: number | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_midi_track_routing", {
    trackId,
    port,
    channel,
  });
}

/**
 * Fire a MIDI clip's messages immediately, to check the wiring without
 * playing the song. A preview: notes are released at once and sweeps land on
 * their end value rather than being stepped over time.
 */
export async function previewMidiClip(clip: MidiClipSummary): Promise<void> {
  return invokeCommand<void>("preview_midi_clip", { clip });
}

/** Turn a MIDI track's output on or off (its equivalent of mute). */
export async function setMidiTrackEnabled(
  trackId: string,
  enabled: boolean,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_midi_track_enabled", {
    trackId,
    enabled,
  });
}

/** Turn the automation lane on or off without deleting its cues. */
export async function setAutomationTrackEnabled(
  enabled: boolean,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_automation_track_enabled", {
    enabled,
  });
}

/** MIDI output ports available to send to (lighting desks, lyric software). */
/** Font families installed on this device (names only, sorted). Empty
 * outside the app or when the scan fails: the UI keeps its own fonts. */
export async function listSystemFonts(): Promise<string[]> {
  if (!isTauriApp) return [];
  try {
    const names = await invokeCommand<string[]>("list_system_fonts");
    return Array.isArray(names) ? names : [];
  } catch {
    return [];
  }
}

export async function getMidiOutputs(): Promise<string[]> {
  return invokeCommand<string[]>("get_midi_outputs");
}

/** What MIDI can do on this platform. The UI shows MIDI tabs from this. */
export type MidiCapabilities = {
  available: boolean;
  bluetoothPairing: boolean;
  networkSession: boolean;
  virtualPorts: boolean;
};

export async function getMidiCapabilities(): Promise<MidiCapabilities> {
  return invokeCommand<MidiCapabilities>("get_midi_capabilities");
}

/**
 * MIDI ports and whether the selected ones are open. `*Waiting` = a port is
 * selected but its device is missing; it reopens by itself when it returns.
 */
export type MidiDevicesStatus = {
  inputs: string[];
  outputs: string[];
  inputConnected: boolean;
  inputWaiting: boolean;
  outputConnected: boolean;
  outputWaiting: boolean;
};

export async function getMidiStatus(): Promise<MidiDevicesStatus> {
  return invokeCommand<MidiDevicesStatus>("get_midi_status");
}

/** A Bluetooth LE MIDI device found by an Android scan. */
export type BluetoothMidiDevice = { address: string; name: string };

/**
 * Error codes the Bluetooth MIDI commands reject with, for a clear message.
 * Anything else is an unexpected error string.
 */
export const BLUETOOTH_MIDI_ERRORS = {
  permissionDenied: "bluetooth_permission_denied",
  bluetoothOff: "bluetooth_off",
  unsupported: "bluetooth_unsupported",
} as const;

/** Android: scan ~10 s for BLE MIDI devices (asks for permissions first). */
export async function scanBluetoothMidi(): Promise<BluetoothMidiDevice[]> {
  return invokeCommand<BluetoothMidiDevice[]>("scan_bluetooth_midi");
}

/** Android: connect to a scanned device; it is reopened on every launch. */
export async function connectBluetoothMidi(address: string): Promise<void> {
  return invokeCommand<void>("connect_bluetooth_midi", { address });
}

/** iOS: the system Bluetooth MIDI pairing panel. Resolves when it closes. */
export async function pairBluetoothMidi(): Promise<void> {
  return invokeCommand<void>("pair_bluetooth_midi");
}

/** "Reconnect": Android reopens remembered devices, iOS shows the panel. */
export async function reconnectBluetoothMidi(): Promise<void> {
  return invokeCommand<void>("reconnect_bluetooth_midi");
}

/** Fired when MIDI devices appear or disappear (hot-plug, reconnection). */
export async function listenToMidiDevicesChanged(
  handler: (status: MidiDevicesStatus) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<MidiDevicesStatus>("midi:devices_changed", (event) => {
    handler(event.payload);
  });
}

/** Fire a short note so the user can confirm the cabling reaches the target. */
export async function sendMidiTestNote(
  channel = 1,
  note = 60,
): Promise<void> {
  return invokeCommand<void>("send_midi_test_note", { channel, note });
}

export async function upsertAutomationCue(
  cue: AutomationCueSummary,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("upsert_automation_cue", { cue });
}

export async function deleteAutomationCue(cueId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_automation_cue", { cueId });
}

export async function addAutomationTrack(
  afterTrackId: string | null = null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("add_automation_track", {
    afterTrackId,
  });
}

export async function removeAutomationTrack(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("remove_automation_track", {});
}

export async function setAutomationTrackPosition(
  afterTrackId: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_automation_track_position", {
    afterTrackId,
  });
}

export async function upsertMixScene(scene: MixSceneSummary): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("upsert_mix_scene", { scene });
}

export async function deleteMixScene(sceneId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_mix_scene", { sceneId });
}

/** Reorder the mix scenes (the editor's list and the MIDI scene slots). */
export async function reorderMixScenes(sceneIds: string[]): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("reorder_mix_scenes", { sceneIds });
}

/** Engage, toggle or release a mix scene by hand (live state, no undo). */
export async function triggerMixScene(
  sceneId: string,
  mode: MixSceneMode,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("trigger_mix_scene", { sceneId, mode });
}

export async function createSectionMarker(
  startSeconds: number,
  options?: {
    kind?: MarkerKind;
    variant?: number | null;
    name?: string;
    /** "cue" puts a section kind in the cue lane (the spot has a section). */
    categoryOverride?: MarkerCategory | null;
    /** Anuncio personalizado (`kind: "custom_cue"`): el nombre de su WAV. */
    cueName?: string | null;
  },
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_section_marker", {
    startSeconds,
    kind: options?.kind ?? null,
    variant: options?.variant ?? null,
    name: options?.name ?? null,
    categoryOverride: options?.categoryOverride ?? null,
    cueName: options?.cueName ?? null,
  });
}

/** Move and/or rename a marker. Pass `categoryOverride` only when the edit
 * changed which ruler lane the marker sits in (a vertical drag); omitting it
 * leaves the marker's current category alone. */
export async function updateSectionMarker(
  sectionId: string,
  name: string,
  startSeconds: number,
  categoryOverride?: MarkerCategory,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_section_marker", {
    sectionId,
    name,
    startSeconds,
    categoryOverride: categoryOverride ?? null,
  });
}

export async function deleteSectionMarker(sectionId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_section_marker", { sectionId });
}

/** A ruler marker of any kind: section/cue flags share `Marker`, tempo and
 * time-signature markers are their own lists. */
export type RulerMarkerKind = "section" | "tempo" | "timeSignature";
export type RulerMarkerRef = { kind: RulerMarkerKind; id: string };
/** A marker and where it should end up (move) or where its copy goes
 * (duplicate), in view seconds. */
export type RulerMarkerPlacement = RulerMarkerRef & {
  startSeconds: number;
  /** Duplicating a section only: the lane the copy lands in. */
  categoryOverride?: MarkerCategory;
};

/** Moves a multi-selection of ruler markers. One undo step. */
export async function moveRulerMarkers(
  moves: RulerMarkerPlacement[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_ruler_markers", { moves });
}

/** Copies each marker to the given position. One undo step. */
export async function duplicateRulerMarkers(
  copies: RulerMarkerPlacement[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("duplicate_ruler_markers", { copies });
}

/** Deletes a multi-selection of ruler markers. One undo step. */
export async function deleteRulerMarkers(
  markers: RulerMarkerRef[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_ruler_markers", { markers });
}

export async function assignSectionMarkerDigit(
  sectionId: string,
  digit: number | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("assign_section_marker_digit", { sectionId, digit });
}

export async function setSectionMarkerKind(
  sectionId: string,
  kind: MarkerKind,
  variant?: number | null,
  cueName?: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_section_marker_kind", {
    sectionId,
    kind,
    variant: variant ?? null,
    cueName: cueName ?? null,
  });
}

/** Los anuncios personalizados (WAV de la carpeta del usuario y los que no
 * son de serie en la carpeta de cues del idioma). Recarga además el banco de
 * la voz guía, para que un archivo recién añadido suene ya. */
export async function listCustomVoiceCues(): Promise<CustomVoiceCue[]> {
  return invokeCommand<CustomVoiceCue[]>("list_custom_voice_cues");
}

/** Abre la carpeta de anuncios personalizados; devuelve su ruta. */
export async function openCustomCuesFolder(): Promise<string> {
  return invokeCommand<string>("open_custom_cues_folder");
}

/** Guarda como anuncios los audios elegidos (copias en la carpeta). */
export async function importCustomVoiceCues(files: PickedImportFile[]): Promise<void> {
  return invokeCommand<void>("import_custom_voice_cues", { files });
}

/** Borra un anuncio de la carpeta del usuario. */
export async function deleteCustomVoiceCue(name: string): Promise<void> {
  return invokeCommand<void>("delete_custom_voice_cue", { name });
}

/** Cambia cómo se enseña un anuncio; las marcas que lo usan no se tocan. */
export async function renameCustomVoiceCue(name: string, label: string): Promise<void> {
  return invokeCommand<void>("rename_custom_voice_cue", { name, label });
}

/** Hace sonar un anuncio por la salida de la voz guía (`null` lo para).
 * Devuelve los segundos que dura. */
export async function previewCustomVoiceCue(name: string | null): Promise<number> {
  return invokeCommand<number>("preview_custom_voice_cue", { name });
}

export async function setSectionMarkerColor(
  sectionId: string,
  color: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("set_section_marker_color", {
    sectionId,
    color,
  });
}

export async function createTrack(args: {
  name: string;
  kind: TrackKind;
  insertAfterTrackId?: string | null;
  parentTrackId?: string | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_track", args);
}

export async function createClip(args: {
  trackId: string;
  filePath: string;
  timelineStartSeconds: number;
}): Promise<TransportSnapshot> {
  return createClipsBatch([args]);
}

export async function createClipsBatch(args: CreateClipArgs[]): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_clips_batch", { requests: args });
}

export type CreateClipWithAutoTrackArgs = {
  filePath: string;
  timelineStartSeconds: number;
};

/**
 * Drop one or more audio files into a compact-view song column. The backend
 * creates one auto-track per file (name = file stem) and one clip per
 * auto-track, all landing at the same `timelineStartSeconds`. Auto-tracks
 * are deleted automatically the moment their clip is moved elsewhere or
 * removed (so the mixer doesn't accumulate one-shot tracks).
 */
export async function createClipsWithAutoTracks(
  args: CreateClipWithAutoTrackArgs[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_clips_with_auto_tracks", {
    requests: args,
  });
}

export type CreateAudioTrackWithClipArgs = {
  trackName: string;
  filePath: string;
  timelineStartSeconds: number;
};

/**
 * Drop library assets onto the timeline: one persistent audio track per asset
 * (named `trackName`) plus its clip, created in a single backend song update.
 * Replaces the old per-asset create_track + create_clip loop, which rebuilt the
 * whole session once per asset — making a second batch drop onto an already
 * populated song visibly progressive instead of instant.
 */
export async function createAudioTracksWithClips(
  args: CreateAudioTrackWithClipArgs[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_audio_tracks_with_clips", {
    requests: args,
  });
}

/**
 * Reassign a clip to a different track without moving its timeline position.
 * Backs the compact-view right-click "Mover a track…" submenu. When the
 * clip's previous track was auto-created and loses its only clip, the track
 * is removed in the same operation (undo restores both).
 */
export async function moveClipToTrack(args: {
  clipId: string;
  targetTrackId: string;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_clip_to_track", args);
}

export async function moveTrack(args: {
  trackId: string;
  insertAfterTrackId?: string | null;
  insertBeforeTrackId?: string | null;
  parentTrackId?: string | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_track", args);
}

/** RuntimeUpdateKind: ModelOnly — name/metadata only. Use commitTrackMixChange for audio fields. */
export async function updateTrack(args: {
  trackId: string;
  name?: string;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track", args);
}

export async function updateTrackColor(args: {
  trackId: string;
  color: string | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_color", args);
}

/** Colorea por grupo (guía, batería, guitarras…) las pistas dadas, o todas si
 * la lista va vacía. Una entrada de deshacer; si ninguna se reconoce, la
 * revisión del snapshot no cambia. */
export async function colorTracksByGroup(
  trackIds: string[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("color_tracks_by_group", { trackIds });
}

/** Reordena las pistas por grupo (las de cada grupo juntas, sin mezclar
 * canciones). Una entrada de deshacer; si ya estaban así, la revisión no
 * cambia. */
export async function sortTracksByGroup(): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("sort_tracks_by_group");
}

/** Persist a folder track's collapsed state. View-only: never reaches the
 * engine and deliberately isn't undoable. */
export async function updateTrackCollapsed(args: {
  trackId: string;
  collapsed: boolean;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_collapsed", args);
}

/** Persist how much taller than the global track height one track's row is.
 * `heightOffset: null` puts it back on the global height. View-only, like
 * updateTrackCollapsed: never reaches the engine, never undoable. */
export async function updateTrackHeightOffset(args: {
  trackId: string;
  heightOffset: number | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_height_offset", args);
}

export async function commitTrackMixChange(args: {
  trackId: string;
  volume?: number;
  pan?: number;
  muted?: boolean;
  solo?: boolean;
  audioTo?: string;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("commit_track_mix_change", args);
}

export async function updateTrackTransposeEnabled(args: {
  trackId: string;
  transposeEnabled: boolean;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_transpose_enabled", args);
}

/**
 * Words a song template matches dropped stems against so they land on this
 * track (or, on a folder, inside it). The backend trims them and drops empty
 * and repeated ones; an empty list turns matching off for the track.
 */
export async function updateTrackMatchAliases(args: {
  trackId: string;
  aliases: string[];
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_match_aliases", args);
}

/**
 * Qué canales de su fuente saca una pista: estéreo, mono (suma (L+R)/2, no
 * sube el nivel), solo izquierdo o solo derecho (centrados por los dos lados,
 * sin compensar ganancia). Se aplica antes del paneo; no toca el fichero.
 */
export async function updateTrackChannelMode(args: {
  trackId: string;
  channelMode: TrackChannelMode;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_channel_mode", args);
}

/**
 * Guía de la secuencia (voz guía «solo en saltos»): `true` marca la pista,
 * `false` la descarta y `null` la deja a lo que diga su nombre.
 */
export async function updateTrackGuide(args: {
  trackId: string;
  guide: boolean | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_guide", args);
}

/**
 * «Separar canales L/R»: duplica la pista con sus clips apuntando a los mismos
 * ficheros (no copia audio) y deja la original en Solo izquierdo con
 * `leftName` y la nueva, justo debajo, en Solo derecho con `rightName`. Un
 * solo paso de deshacer.
 */
export async function splitTrackChannels(args: {
  trackId: string;
  leftName: string;
  rightName: string;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("split_track_channels", args);
}

/**
 * El conmutador «Mono» de antes del modo de canal (`true` = mono, `false` =
 * estéreo). Se mantiene para invitados de versiones anteriores.
 */
export async function updateTrackMonoDownmix(args: {
  trackId: string;
  monoDownmix: boolean;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_track_mono_downmix", args);
}

export async function updateTrackMixRealtime(args: {
  trackId: string;
  volume?: number;
  pan?: number;
  muted?: boolean;
  solo?: boolean;
}): Promise<void> {
  await invokeCommand("update_track_mix_realtime", args);
}

/**
 * Arrastre del ecualizador de una pista (plan track-eq): solo motor, sin
 * modelo ni deshacer. Quien arrastra lo limita a un envío por frame.
 * `eq: null` quita el EQ.
 */
export async function updateTrackEqRealtime(args: {
  trackId: string;
  eq: TrackEq | null;
}): Promise<void> {
  await invokeCommand("update_track_eq_realtime", args);
}

/**
 * Confirma el EQ de una pista al soltar: modelo + un paso de deshacer + motor.
 * El backend recorta los rangos. `eq: null` quita el EQ. Solo pistas de audio.
 */
export async function commitTrackEqChange(args: {
  trackId: string;
  eq: TrackEq | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("commit_track_eq_change", args);
}

/**
 * El mismo EQ en varias pistas (plan track-eq-2, paso 02): modelo, **un** paso
 * de deshacer y una orden al motor por pista. Solo pistas que llevan EQ.
 */
export async function commitTrackEqsChange(args: {
  changes: { trackId: string; eq: TrackEq | null }[];
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("commit_track_eqs_change", args);
}

/** Arrastre del EQ de máster de una canción (plan track-eq-2): solo motor. */
export async function updateSongMasterEqRealtime(args: {
  regionId: string;
  eq: TrackEq | null;
}): Promise<void> {
  await invokeCommand("update_song_master_eq_realtime", args);
}

/** Confirma el EQ de máster de una canción: modelo + un paso de deshacer. */
export async function commitSongMasterEqChange(args: {
  regionId: string;
  eq: TrackEq | null;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("commit_song_master_eq_change", args);
}

/** Presets de EQ de esta máquina: fábrica primero, después los del usuario. */
export async function listEqPresets(): Promise<EqPreset[]> {
  return invokeCommand<EqPreset[]>("list_eq_presets");
}

/**
 * Guarda un preset de usuario: sin `presetId` crea uno nuevo, con él lo
 * sustituye (renombrar). Devuelve la lista completa.
 */
export async function saveEqPreset(args: {
  presetId: string | null;
  name: string;
  eq: TrackEq;
}): Promise<EqPreset[]> {
  return invokeCommand<EqPreset[]>("save_eq_preset", args);
}

/** Borra un preset de usuario. Devuelve la lista completa. */
export async function deleteEqPreset(presetId: string): Promise<EqPreset[]> {
  return invokeCommand<EqPreset[]>("delete_eq_preset", { presetId });
}
/** Biblioteca de cues de esta máquina (plan cue-library): items sueltos y packs. */
export async function listCueLibrary(): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("list_cue_library");
}

/** Sin `id` crea un item; con él lo sustituye. Devuelve la biblioteca. */
export async function saveCueItem(item: CueItem): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("save_cue_item", { item });
}

export async function saveCuePack(pack: CuePack): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("save_cue_pack", { pack });
}

/** Nombre, grupo y color; omitir un campo lo deja como está. */
export async function updateCueItemMeta(args: {
  entryKind: CueEntryKind;
  entryId: string;
  name?: string;
  group?: string;
  color?: string;
}): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("update_cue_item_meta", args);
}

export async function duplicateCueEntry(
  entryKind: CueEntryKind,
  entryId: string,
): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("duplicate_cue_entry", { entryKind, entryId });
}

export async function deleteCueEntry(
  entryKind: CueEntryKind,
  entryId: string,
): Promise<CueLibraryData> {
  return invokeCommand<CueLibraryData>("delete_cue_entry", { entryKind, entryId });
}

/**
 * Lee `.mid`, `.alc` y `.als` (los `.alp` dan un error claro) y devuelve items y
 * reglas deducidas de los locators, sin guardar nada.
 */
export async function readCueFiles(paths: string[]): Promise<CueImportPreview> {
  return invokeCommand<CueImportPreview>("read_cue_files", { paths });
}

/** Biblioteca comunitaria de cues: todo el HTTP lo hace Rust contra un dominio fijo. */
export async function communityList(query: string, tag: string, page: number): Promise<CommunityPackList> {
  return invokeCommand<CommunityPackList>("cue_community_list", { query, tag, page });
}

/** Descarga y valida un pack sin guardarlo. */
export async function communityGet(id: string): Promise<CommunityPackDetail> {
  return invokeCommand<CommunityPackDetail>("cue_community_get", { id });
}

/** Guarda el pack en la biblioteca local. No toca ninguna sesión. */
export async function communityInstall(id: string): Promise<CommunityPackSummary> {
  return invokeCommand<CommunityPackSummary>("cue_community_install", { id });
}

export async function communityUpload(packId: string, meta: CommunityUploadMeta, token: string): Promise<CommunityUpload> {
  return invokeCommand<CommunityUpload>("cue_community_upload", { packId, meta, token });
}

export async function communityUploads(): Promise<CommunityUpload[]> {
  return invokeCommand<CommunityUpload[]>("cue_community_uploads");
}

export async function communityReport(id: string, token: string): Promise<void> {
  return invokeCommand<void>("cue_community_report", { id, token });
}

/** Exporta un pack como `.ltcues` con el diálogo de guardar. `false` si se cancela. */
export async function exportCuePack(pack: CuePack): Promise<boolean> {
  return invokeCommand<boolean>("export_cue_pack", { pack });
}

/** Clips MIDI y cues de la sesión abierta como elementos portables, sin guardarlos. */
export async function captureCueItems(args: {
  clipIds: string[];
  cueIds: string[];
}): Promise<CueItem[]> {
  return invokeCommand<CueItem[]>("capture_cue_items", args);
}

/**
 * Coloca elementos de la biblioteca en la sesión como un solo paso de deshacer.
 * `atSeconds` va en tiempo de vista. Con `targetTrackId` manda ese carril MIDI;
 * sin él se casa por el nombre del destino y, si no hay pista, se crea (D6).
 * Si alguna referencia no casa, `outcome.needsAssignment` la lista y no se toca
 * nada: se vuelve a llamar con `assignments`.
 */
export async function placeCueItems(args: {
  requests: CuePlacementRequest[];
  targetTrackId?: string | null;
  assignments?: CueAssignment[];
}): Promise<PlaceCueResult> {
  return invokeCommand<PlaceCueResult>("place_cue_items", args);
}

/** Qué haría aplicar el pack a esas canciones, sin tocar nada. */
export async function previewCuePack(args: {
  pack: CuePack;
  regionIds: string[];
}): Promise<CuePackPreview> {
  return invokeCommand<CuePackPreview>("preview_cue_pack", args);
}

/**
 * Aplica el pack a las canciones en un solo paso de deshacer: sustituye lo que
 * colocó antes (si no se tocó a mano) y no rellena los huecos editados. Si hay
 * referencias sin casar devuelve `outcome.needsAssignment` y no cambia nada.
 */
export async function applyCuePack(args: {
  pack: CuePack;
  regionIds: string[];
  assignments?: CueAssignment[];
  /** Pista MIDI donde van todos los clips; sin ella, cada uno a la de su destino. */
  targetTrackId?: string | null;
}): Promise<CueApplyPackResult> {
  return invokeCommand<CueApplyPackResult>("apply_cue_pack", args);
}

/** Un pack con lo montado en una canción (items, reglas, escenas); no guarda. */
export async function captureCuePack(args: {
  regionId: string;
  clipIds?: string[];
  cueIds?: string[];
}): Promise<CuePack> {
  return invokeCommand<CuePack>("capture_cue_pack", args);
}


/**
 * RTA del editor de EQ: qué pista analiza el motor (después de su EQ, antes
 * del fader). `null` lo apaga y el motor deja de copiar audio.
 */
export async function setTrackEqAnalyzer(trackId: string | null): Promise<void> {
  await invokeCommand("set_track_eq_analyzer", { trackId });
}

/**
 * RTA: bandas en dB (0 dB = seno a fondo de escala), espaciadas en log de
 * 20 Hz a 20 kHz: la banda `i` de `n` está en `20 * 1000^(i / (n - 1))` Hz.
 * Vacío si no hay análisis.
 */
export async function getTrackEqSpectrum(): Promise<number[]> {
  return invokeCommand<number[]>("get_track_eq_spectrum");
}

/**
 * RTA del anfitrión por evento (plan track-eq-2, paso 07): `{ trackId, bands }`
 * mientras su analizador está puesto. Lo usa un invitado de red, cuyo motor
 * no suena.
 */
export async function listenToEqSpectrum(
  handler: (event: { trackId: string; bands: number[] }) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ trackId: string; bands: number[] }>(
    sessionEventName("audio:eq_spectrum"),
    (event) => handler(event.payload),
  );
}

export async function setMetronomeEnabledRealtime(enabled: boolean): Promise<void> {
  await invokeCommand("set_metronome_enabled_realtime", { enabled });
}

export async function setMetronomeVolumeRealtime(volume: number): Promise<void> {
  await invokeCommand("set_metronome_volume_realtime", { volume });
}

/**
 * Refresh native memory with a compact UI breadcrumb. This bypasses the normal
 * invoke wrapper so a failed diagnostic heartbeat cannot recursively create an
 * error or interfere with playback.
 */
export async function reportUiDiagnosticState(
  state: Record<string, unknown>,
): Promise<void> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("report_ui_diagnostic_state", {
      state: JSON.stringify(state),
    });
  } catch {
    // Diagnostics must never affect the timeline.
  }
}

export async function setVoiceGuideVolumeRealtime(volume: number): Promise<void> {
  await invokeCommand("set_voice_guide_volume_realtime", { volume });
}

export async function setMetronomeSoundRealtime(
  settings: AppSettings,
): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_metronome_sound_realtime", {
    settings,
  });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function setVoiceGuideConfigRealtime(
  settings: AppSettings,
): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_voice_guide_config_realtime", {
    settings,
  });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

// ── Loops de batería y one shots (plan drum-loops) ───────────────────────────

export async function getRhythmLibrary(): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("get_rhythm_library");
}

export async function getRhythmState(): Promise<RhythmMeterPayload> {
  return invokeCommand<RhythmMeterPayload>("get_rhythm_state");
}

export async function saveLoopPattern(pattern: RhythmLoopPattern): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("save_loop_pattern", { pattern });
}

export async function deleteLoopPattern(patternId: string): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("delete_loop_pattern", { patternId });
}

export async function saveDrumKit(kit: RhythmDrumKit): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("save_drum_kit", { kit });
}

export async function deleteDrumKit(kitId: string): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("delete_drum_kit", { kitId });
}

export async function saveOneShotSet(set: RhythmOneShotSet): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("save_one_shot_set", { set });
}

/** Copia el patrón (con su kit) en la canción: viaja con la sesión (D5). */
export async function assignLoopToSong(
  regionId: string,
  pattern: RhythmLoopPattern,
  options: { autostart?: boolean; initialRows?: RhythmLoopRowLiveState[] } = {},
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("assign_loop_to_song", {
    regionId,
    pattern,
    autostart: options.autostart ?? null,
    initialRows: options.initialRows ?? null,
  });
}

/** Escucha un borrador del editor sin guardarlo; `null` vuelve al activo. */
export async function previewLoopPattern(pattern: RhythmLoopPattern | null): Promise<void> {
  return invokeCommand<void>("preview_loop_pattern", { pattern });
}

export async function clearSongLoop(regionId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("clear_song_loop", { regionId });
}

// Directo: camino rápido del motor (sin snapshot). `false` = disparo descartado.
export async function loopToggle(): Promise<boolean> {
  return invokeCommand<boolean>("loop_toggle");
}

/** Arranca o para el loop sin alternar (el ▶ del editor). */
export async function setLoopPlaying(playing: boolean): Promise<void> {
  return invokeCommand<void>("set_loop_playing", { playing });
}

export async function loopToggleRow(row: number): Promise<boolean> {
  return invokeCommand<boolean>("loop_toggle_row", { row });
}

export async function loopSetRow(row: number, variation: number): Promise<boolean> {
  return invokeCommand<boolean>("loop_set_row", { row, variation });
}

export async function loopSetAllRows(variation: number): Promise<boolean> {
  return invokeCommand<boolean>("loop_set_all_rows", { variation });
}

export async function oneShotDown(pad: number, velocity?: number): Promise<boolean> {
  return invokeCommand<boolean>("one_shot_down", { pad, velocity: velocity ?? null });
}

export async function oneShotUp(pad: number): Promise<boolean> {
  return invokeCommand<boolean>("one_shot_up", { pad });
}

export async function oneShotsStopAll(): Promise<boolean> {
  return invokeCommand<boolean>("one_shots_stop_all");
}

export async function setLoopConfig(config: {
  clockMode: LoopClockMode;
  freeBpm: number;
  quantize: LoopQuantize;
  output: string;
  volume: number;
  followTransport?: boolean;
}): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_loop_config", {
    ...config,
    followTransport: config.followTransport ?? null,
  });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function setOneShotConfig(output: string, volume: number): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_one_shot_config", { output, volume });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function setActivePattern(patternId: string): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_active_pattern", { patternId });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function setOneShotBank(bank: number): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_one_shot_bank", { bank });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function getRhythmPacksCatalog(): Promise<RhythmPacksCatalog> {
  return invokeCommand<RhythmPacksCatalog>("get_rhythm_packs_catalog");
}

export async function downloadRhythmPack(packId: string): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("download_rhythm_pack", { packId });
}

export async function deleteRhythmPack(packId: string): Promise<RhythmLibrary> {
  return invokeCommand<RhythmLibrary>("delete_rhythm_pack", { packId });
}

export async function listenToRhythmPackProgress(
  handler: (progress: RhythmPackProgress) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<RhythmPackProgress>("rhythm:pack-progress", (event) => handler(event.payload));
}

export async function listRhythmSamples(): Promise<RhythmSampleEntry[]> {
  return invokeCommand<RhythmSampleEntry[]>("list_rhythm_samples");
}

export async function importUserSample(path: string, kind: UserSampleKind): Promise<RhythmSampleRef> {
  return invokeCommand<RhythmSampleRef>("import_user_sample", { path, kind });
}

// ── Downloadable languages ───────────────────────────────────────────────────

export async function getLanguagesCatalog(): Promise<LanguagesCatalog> {
  return invokeCommand<LanguagesCatalog>("get_languages_catalog");
}

export async function getInstalledLanguages(): Promise<InstalledLanguages> {
  return invokeCommand<InstalledLanguages>("get_installed_languages");
}

export async function downloadLanguage(
  code: string,
  kind: LanguagePackKind,
): Promise<InstalledLanguages> {
  return invokeCommand<InstalledLanguages>("download_language", { code, kind });
}

export async function deleteLanguage(
  code: string,
  kind: LanguagePackKind,
): Promise<InstalledLanguages> {
  return invokeCommand<InstalledLanguages>("delete_language", { code, kind });
}

export async function listenToLanguageDownloadProgress(
  handler: (event: LanguageDownloadProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<LanguageDownloadProgressEvent>("language:download-progress", (event) => {
    handler(event.payload);
  });
}

// ── Ambient pads ─────────────────────────────────────────────────────────────

export async function getPadsCatalog(): Promise<PadsCatalog> {
  return invokeCommand<PadsCatalog>("get_pads_catalog");
}

export async function downloadPad(padId: string): Promise<void> {
  return invokeCommand<void>("download_pad", { padId });
}

export async function deletePad(padId: string): Promise<AppSettings> {
  return invokeCommand<AppSettings>("delete_pad", { padId });
}

// ── User-created pads (pad manager) ──────────────────────────────────────────

export async function createUserPad(name: string): Promise<PadCatalogEntry> {
  return invokeCommand<PadCatalogEntry>("create_user_pad", { name });
}

export async function renameUserPad(
  padId: string,
  name: string,
): Promise<PadCatalogEntry> {
  return invokeCommand<PadCatalogEntry>("rename_user_pad", { padId, name });
}

// Assigns an audio file to one tonality (0..11) of a user pad; decodes to WAV.
export async function assignPadKey(
  padId: string,
  keyIndex: number,
  sourcePath: string,
): Promise<PadCatalogEntry> {
  return invokeCommand<PadCatalogEntry>("assign_pad_key", {
    padId,
    keyIndex,
    sourcePath,
  });
}

export async function clearPadKey(
  padId: string,
  keyIndex: number,
): Promise<PadCatalogEntry> {
  return invokeCommand<PadCatalogEntry>("clear_pad_key", { padId, keyIndex });
}

export async function setPadConfigRealtime(
  settings: AppSettings,
): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("set_pad_config_realtime", { settings });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function setPadVolumeRealtime(volume: number): Promise<void> {
  await invokeCommand("set_pad_volume_realtime", { volume });
}

// Decodes and swaps in the selected key — call ONLY when the pad id or key
// changes (it does the slow MP3 decode off the command path). Volume / enable /
// routing must use setPadConfigRealtime instead, which never decodes.
export async function loadPadKey(
  settings: AppSettings,
): Promise<AppSettings> {
  const saved = await invokeCommand<AppSettings>("load_pad_key", { settings });
  return guestMirrorMode ? guestSettings.overlay(saved) : saved;
}

export async function listenToPadDownloadProgress(
  handler: (event: PadDownloadProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<PadDownloadProgressEvent>("pad:download-progress", (event) => {
    handler(event.payload);
  });
}

export async function deleteTrack(trackId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_track", { trackId });
}

// Deletes a multi-track selection in a single backend call (one engine sync +
// snapshot + history entry), so the tracks vanish together instead of one by
// one. Mirrors deleteClips for the multi-clip case.
export async function deleteTracks(
  trackIds: string[],
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_tracks", { trackIds });
}

// ── Cloud (the user's own Google Drive, OneDrive or Dropbox) ─────────────────
//
// LibreTracks hosts nothing: these move `.ltpkg` / `.ltset` packages in and out
// of an account the USER owns, under a folder of the app's own with `Songs/`
// and `Sessions/` inside. The token lives in the OS credential store on the
// device and never reaches us.
//
// Several accounts can be connected at once, one per provider, so every call
// but the status names the provider it is for.
//
// Explicit transfers, not sync: nothing runs in the background, so there is
// never a conflict to resolve.

/** Stable provider key, as the backend sends and expects it. */
export type CloudProviderId = "google-drive" | "onedrive" | "dropbox";

/** Which of the cloud folders a listing refers to. */
export type CloudFolder = "songs" | "sessions" | "templates";

export type CloudStatus = {
  provider: CloudProviderId;
  /** Product name, shown as is. */
  name: string;
  /**
   * Whether this build can reach the provider at all. Distinct from
   * `connected`: a build compiled without the OAuth credentials walks the user
   * through the entire consent screen and only then fails, so the UI hides or
   * disables the provider instead of letting that happen.
   */
  configured: boolean;
  connected: boolean;
};

export type CloudQuota = {
  usedBytes: number;
  /** Null on an account with no ceiling. */
  limitBytes: number | null;
  freeBytes: number | null;
};

export type CloudFile = {
  id: string;
  name: string;
  sizeBytes: number;
  modified: string | null;
};

/** Progress of an upload or download, emitted as `cloud:transfer-progress`. */
export type CloudTransferProgressEvent = {
  doneBytes: number;
  totalBytes: number;
  percent: number;
  emittedAtUnixMs: number;
};

/** What moves and how many wait, emitted as `cloud:transfer-queue`. */
export type CloudTransferQueueEvent = {
  active: { id: number; name: string; direction: "upload" | "download" } | null;
  waiting: number;
};

/** Every provider the app knows, in display order, with its state. */
export async function getCloudStatus(): Promise<CloudStatus[]> {
  return invokeCommand<CloudStatus[]>("cloud_status");
}

/**
 * Open the system browser and complete the OAuth sign-in.
 *
 * Resolves only once the user has granted access and the token is stored, so a
 * caller can refresh its status straight after. Rejects if they cancel the
 * consent screen or take longer than five minutes.
 */
export async function connectCloud(provider: CloudProviderId): Promise<void> {
  return invokeCommand<void>("cloud_connect", { provider });
}

/**
 * Forget one provider's account and drop its credentials from the OS store.
 * The other connected accounts are untouched.
 */
export async function disconnectCloud(provider: CloudProviderId): Promise<void> {
  return invokeCommand<void>("cloud_disconnect", { provider });
}

// Planning Center (plan smart-chart-import): the account and read-only calls.
// All the HTTP is in Rust (`libretracks-pco`); these only invoke it.

export type PcoAccount = { name: string; organization: string };

/** A failed Planning Center call, as `libretracks-pco` serializes `PcoError`. */
export type PcoErrorInfo =
  | { code: "notConfigured" | "signedOut" | "noServicesAccess" | "notFound" | "noEditPermission" }
  | { code: "rateLimited"; retryAfterSecs: number }
  | { code: "network" | "unexpected"; message: string }
  | { code: "provider"; status: number; detail: string };

export type PcoStatus = {
  configured: boolean;
  state: "disconnected" | "connected" | "expired";
  account: PcoAccount | null;
  error: PcoErrorInfo | null;
};

export type PcoPage<T> = { items: T[]; page: number; hasMore: boolean; total: number | null };

export type PcoSong = {
  id: string;
  title: string;
  author: string | null;
  ccliNumber: string | null;
  lastScheduledAt: string | null;
};

export type PcoServiceType = { id: string; name: string };

export type PcoPlan = {
  id: string;
  title: string | null;
  dates: string | null;
  sortDate: string | null;
  seriesTitle: string | null;
};

export async function getPcoStatus(): Promise<PcoStatus> {
  return invokeCommand<PcoStatus>("pco_status");
}

/** Opens the system browser; resolves once the token is stored. */
export async function signInPco(): Promise<void> {
  return invokeCommand<void>("pco_sign_in");
}

export async function signOutPco(): Promise<void> {
  return invokeCommand<void>("pco_sign_out");
}

export async function searchPcoSongs(query: string, page = 0): Promise<PcoPage<PcoSong>> {
  return invokeCommand<PcoPage<PcoSong>>("pco_search_songs", { query, page });
}

export async function getPcoArrangements(songId: string): Promise<PcoArrangement[]> {
  return invokeCommand<PcoArrangement[]>("pco_arrangements", { songId });
}

export async function getPcoArrangement(songId: string, arrangementId: string): Promise<PcoArrangement> {
  return invokeCommand<PcoArrangement>("pco_arrangement", { songId, arrangementId });
}

export async function getPcoServiceTypes(): Promise<PcoServiceType[]> {
  return invokeCommand<PcoServiceType[]>("pco_service_types");
}

export async function getPcoUpcomingPlans(serviceTypeId: string): Promise<PcoPlan[]> {
  return invokeCommand<PcoPlan[]>("pco_upcoming_plans", { serviceTypeId });
}

export async function getPcoPlanItems(serviceTypeId: string, planId: string): Promise<PcoPlanItem[]> {
  return invokeCommand<PcoPlanItem[]>("pco_plan_items", { serviceTypeId, planId });
}

/** What "Save to Planning Center" writes to an arrangement. */
export type PcoArrangementWrite = {
  /** Only for a new arrangement. */
  name?: string;
  chordChart: string;
  chordChartKey: string;
  /** Absent: the arrangement's sequence is left as it is. */
  sequence?: string[];
  /** The song's duration in whole seconds (Planning Center's `length`).
   * Absent: the arrangement's length is left as it is. */
  length?: number;
  /** The tempo the song starts at. Absent: left as it is. */
  bpm?: number;
  /** The time signature the song starts in ("4/4"). Absent: left as it is. */
  meter?: string;
};

/** A new arrangement in the song (the default of "Save to Planning Center"). */
export async function createPcoArrangement(songId: string, write: PcoArrangementWrite): Promise<PcoArrangement> {
  return invokeCommand<PcoArrangement>("pco_create_arrangement", { songId, write });
}

/** Replaces an arrangement's chart, key and sequence: the user's explicit choice. */
export async function updatePcoArrangement(
  songId: string,
  arrangementId: string,
  write: PcoArrangementWrite,
): Promise<PcoArrangement> {
  return invokeCommand<PcoArrangement>("pco_update_arrangement", { songId, arrangementId, write });
}

/** A plan item matched to the session's songs by title (Rust `lyrics_match`). */
export type PcoTitleMatch = { id: string; exact: string | null; suggestions: string[] };

export async function matchPcoTitles(
  items: Array<{ id: string; title: string }>,
  songs: Array<{ id: string; title: string }>,
): Promise<PcoTitleMatch[]> {
  return invokeCommand<PcoTitleMatch[]>("pco_match_titles", { items, songs });
}

/**
 * Quota of the whole account, not of LibreTracks.
 *
 * Drive counts Gmail and Photos against the same allowance (OneDrive does the
 * same with Outlook attachments), so showing only what LibreTracks occupies
 * leaves the user unable to explain why a session does not fit.
 */
export async function getCloudQuota(provider: CloudProviderId): Promise<CloudQuota> {
  return invokeCommand<CloudQuota>("cloud_quota", { provider });
}

export async function listCloudFiles(
  provider: CloudProviderId,
  folder: CloudFolder,
): Promise<CloudFile[]> {
  return invokeCommand<CloudFile[]>("cloud_list", { provider, folder });
}

/** What became of the files chosen in Google's picker, by name. */
export type PickedCloudFiles = {
  added: string[];
  /** Packages outside the app's folders, which the lists do not show. */
  elsewhere: string[];
  notPackages: string[];
};

/**
 * Open Google's file picker in the browser, so the app may see packages the
 * user uploaded to their Drive by other means. Computer only.
 */
export async function pickDriveFiles(): Promise<PickedCloudFiles> {
  return invokeCommand<PickedCloudFiles>("cloud_pick_drive_files");
}

/** Upload a package or template, filed under Songs, Sessions or Templates by its extension. */
export async function uploadToCloud(
  provider: CloudProviderId,
  localPath: string,
): Promise<CloudFile> {
  return invokeCommand<CloudFile>("cloud_upload", { provider, localPath });
}

/** Download a package into `destDir`; resolves with the local path it landed on. */
export async function downloadFromCloud(
  provider: CloudProviderId,
  fileId: string,
  fileName: string,
  destDir: string,
  /** From the listing; lets the backend refuse a download that cannot fit. 0 = unknown. */
  sizeBytes?: number,
): Promise<string> {
  return invokeCommand<string>("cloud_download", {
    provider,
    fileId,
    fileName,
    destDir,
    sizeBytes: sizeBytes && sizeBytes > 0 ? sizeBytes : null,
  });
}

/** Abort that upload/download. Safe when it has just completed. */
export async function cancelCloudTransfer(transferId: number): Promise<void> {
  return invokeCommand<void>("cloud_cancel_transfer", { transferId });
}

export async function deleteCloudFile(
  provider: CloudProviderId,
  fileId: string,
): Promise<void> {
  return invokeCommand<void>("cloud_delete", { provider, fileId });
}

/**
 * Subscribe to upload/download progress.
 *
 * Fires per resumable chunk on upload and per network chunk on download, so it
 * is frequent: keep the handler cheap and let the store hold the value rather
 * than re-rendering a tree from it directly.
 */
export async function listenToCloudTransferProgress(
  handler: (progress: CloudTransferProgressEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<CloudTransferProgressEvent>("cloud:transfer-progress", (event) => {
    handler(event.payload);
  });
}

/** Subscribe to the line of transfers: they run one at a time, in order. */
export async function listenToCloudTransferQueue(
  handler: (queue: CloudTransferQueueEvent) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<CloudTransferQueueEvent>("cloud:transfer-queue", (event) => {
    handler(event.payload);
  });
}

/**
 * Scratch directory for packages on their way to or from the cloud.
 *
 * A download has to land somewhere before it can be imported, and an upload has
 * to be written before it can be sent. Neither is a file the user keeps, so
 * neither is worth a location prompt in a flow they experience as one step.
 */
export async function getCloudStagingDir(): Promise<string> {
  return invokeCommand<string>("cloud_staging_dir");
}

/**
 * Delete a staged package once its transfer is finished.
 *
 * These are whole `.ltset` packages, so leaving them for whatever eventually
 * clears the cache is not good enough on a phone. Refused for any path outside
 * the staging directory.
 */
export async function discardStagedPackage(path: string): Promise<void> {
  return invokeCommand<void>("cloud_discard_staged", { path });
}

// ---------------------------------------------------------------------------
// Video (docs/plans/completed/video-output). Positions are view seconds, like every
// other timeline command; the backend stores them in source time.
// ---------------------------------------------------------------------------

export async function createVideoClip(args: {
  trackId: string;
  filePath: string;
  timelineStartSeconds: number;
  sourceStartSeconds: number;
  durationSeconds: number;
}): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("create_video_clip", args);
}

export async function updateVideoClip(
  clipId: string,
  props: VideoClipProps,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("update_video_clip", { clipId, props });
}

export async function moveVideoClip(
  clipId: string,
  timelineStartSeconds: number,
  targetTrackId: string | null = null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("move_video_clip", {
    clipId,
    timelineStartSeconds,
    targetTrackId,
  });
}

export async function trimVideoClip(
  clipId: string,
  startSeconds: number,
  endSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("trim_video_clip", {
    clipId,
    startSeconds,
    endSeconds,
  });
}

export async function splitVideoClips(
  clipIds: string[],
  splitSeconds: number,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("split_video_clips", {
    clipIds,
    splitSeconds,
  });
}

export async function duplicateVideoClips(clipIds: string[]): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("duplicate_video_clips", { clipIds });
}

export async function deleteVideoClips(clipIds: string[]): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("delete_video_clips", { clipIds });
}

export async function getVideoMediaStatus(): Promise<VideoLibraryStatus> {
  return invokeCommand<VideoLibraryStatus>("video_media_status");
}

export async function importVideoFiles(
  filePaths: string[],
  folderPath: string | null = null,
): Promise<VideoImportResult> {
  return invokeCommand<VideoImportResult>("import_video_files", {
    filePaths,
    folderPath,
  });
}

export async function listVideoAssets(): Promise<VideoAssetSummary[]> {
  return invokeCommand<VideoAssetSummary[]>("list_video_assets");
}

/** Take a video out of the session library. Refused while a clip uses it. */
export async function deleteVideoAsset(filePath: string): Promise<VideoAssetSummary[]> {
  return invokeCommand<VideoAssetSummary[]>("delete_video_asset", { filePath });
}

export async function requestVideoThumbnails(
  filePaths: string[],
  urgent: boolean,
): Promise<void> {
  return invokeCommand<void>("request_video_thumbnails", { filePaths, urgent });
}

/** The cached strip, or null when it is still being made (it is queued and
 * `video:thumbnails-ready` fires when done). */
export async function getVideoThumbnails(
  filePath: string,
): Promise<VideoThumbnailStrip | null> {
  return invokeCommand<VideoThumbnailStrip | null>("get_video_thumbnails", {
    filePath,
  });
}

export async function listenToVideoThumbnailsReady(
  handler: (event: { filePath: string }) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ filePath: string }>(sessionEventName("video:thumbnails-ready"), (event) => {
    handler(event.payload);
  });
}

/** Put library videos on the timeline back to back, on `targetTrackId` when
 * it is a video track or on a new video track otherwise. One undo step. */
export async function placeVideoClips(
  items: { filePath: string; durationSeconds: number }[],
  timelineStartSeconds: number,
  targetTrackId: string | null,
): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("place_video_clips", {
    items,
    timelineStartSeconds,
    targetTrackId,
  });
}

export async function listVideoDisplays(): Promise<VideoDisplayOption[]> {
  return invokeCommand<VideoDisplayOption[]>("video_list_displays");
}

export async function getVideoOutputStatus(): Promise<VideoOutputStatus> {
  return invokeCommand<VideoOutputStatus>("video_output_status");
}

export async function applyVideoOutputSettings(
  settings: VideoOutputSettings,
): Promise<VideoOutputSettings> {
  return invokeCommand<VideoOutputSettings>("video_apply_settings", { settings });
}

export async function identifyVideoDisplays(): Promise<void> {
  return invokeCommand<void>("video_identify_displays");
}

export async function showVideoTestPattern(on: boolean): Promise<void> {
  return invokeCommand<void>("video_test_pattern", { on });
}

export async function bringVideoOutputToFront(): Promise<void> {
  return invokeCommand<void>("video_bring_to_front");
}

export async function listenToVideoOutputStatus(
  handler: (status: VideoOutputStatus) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<VideoOutputStatus>(sessionEventName("video:output-status"), (event) => {
    handler(event.payload);
  });
}

export async function getVideoSyncStats(): Promise<VideoSyncStats> {
  return invokeCommand<VideoSyncStats>("video_sync_stats");
}

/** The playhead is being dragged to `positionSeconds` (view seconds): the
 * video output shows the frame under it. `null` when the drag ends. */
export async function setVideoScrub(positionSeconds: number | null): Promise<void> {
  return invokeCommand<void>("video_scrub", { positionSeconds });
}

/** Start the latency calibration flash on a beat grid, or stop it (null). */
export async function setVideoCalibration(grid: VideoCalibrationGrid | null): Promise<void> {
  return invokeCommand<void>("video_calibration", { grid });
}

/** Video live control (paso 13): black, fade to black, idle, output on/off. */
export async function videoLiveAction(action: VideoLiveAction): Promise<VideoLiveState> {
  return invokeCommand<VideoLiveState>("video_live_action", { action });
}

export async function getVideoLiveState(): Promise<VideoLiveState> {
  return invokeCommand<VideoLiveState>("video_live_state");
}

export async function listenToVideoLiveState(
  handler: (state: VideoLiveState) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<VideoLiveState>(sessionEventName("video:live-state"), (event) => {
    handler(event.payload);
  });
}

/** Extract a video clip's audio to a WAV on a new track below it (one undo). */
export async function extractVideoAudio(clipId: string): Promise<TransportSnapshot> {
  return invokeCommand<TransportSnapshot>("extract_video_audio", { clipId });
}

export async function listenToVideoAudioExtractProgress(
  handler: (progress: VideoAudioExtractProgress) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<VideoAudioExtractProgress>("video:audio-extract-progress", (event) => {
    handler(event.payload);
  });
}

/** Where a phone picks a video from: its photo gallery, or its files
 * (Downloads, a USB stick, Drive; keeps the real name). */
export type VideoPickSource = "gallery" | "files";

/** Answer "bring the videos too?" (plan video-mobile, paso 08). */
export async function answerVideoImportQuestion(requestId: number, include: boolean): Promise<boolean> {
  return invokeCommand<boolean>("answer_video_import_question", { requestId, include });
}

export async function listenToVideoImportQuestion(
  handler: (question: VideoImportQuestion) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<VideoImportQuestion>("video:import-question", (event) => {
    handler(event.payload);
  });
}

/** Phone: pick videos and copy them into the session. False if cancelled;
 * the outcome arrives as `video:device-import-done`. */
export async function pickAndAddVideos(source: VideoPickSource): Promise<boolean> {
  return invokeCommand<boolean>("pick_and_add_videos", { source });
}

export async function listenToVideoDeviceImportDone(
  handler: (done: DeviceVideoImportDone) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<DeviceVideoImportDone>("video:device-import-done", (event) => {
    handler(event.payload);
  });
}

/** Phone: the external displays changed (plan video-mobile, paso 10). */
export async function listenToVideoDisplays(
  handler: (displays: VideoDisplayOption[]) => void,
): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<VideoDisplayOption[]>("video:displays", (event) => {
    handler(event.payload);
  });
}
