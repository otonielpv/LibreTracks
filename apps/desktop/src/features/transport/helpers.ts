import {
  buildSongTempoRegions,
  getSongBaseBpm,
  getSongBaseTimeSignature,
  markerCategory,
} from "@libretracks/shared/models";
import { isMobileApp } from "@libretracks/shared/desktopApi";
import type {
  AppSettings,
  AudioBackendKind,
  AudioDeviceDescriptor,
  ClipSummary,
  MidiBinding,
  SectionMarkerSummary,
  SongRegionSummary,
  SongView,
} from "@libretracks/shared/models";
import {
  getCumulativeMusicalPosition,
  clientXToLocalX,
  clientYToLocalY,
  screenXToSeconds,
  secondsToScreenX,
} from "./timeline/timelineMath";
import type {
  NativeClientPointCandidate,
  NativeDropCandidateDebug,
  NativeDropCoordinateMode,
  NativeDropDebugRect,
  NativeDroppedFile,
  OptimisticClipOperation,
  TrackDropState,
} from "./types";

type TFunc = (key: string, options?: Record<string, unknown>) => string;

const NUMPAD_NAVIGATION_DIGITS: Record<string, number> = {
  Insert: 0,
  End: 1,
  ArrowDown: 2,
  PageDown: 3,
  ArrowLeft: 4,
  Clear: 5,
  ArrowRight: 6,
  Home: 7,
  ArrowUp: 8,
  PageUp: 9,
};

const MIDI_NOTE_NAMES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
];

export function getNativeCandidatePointerDelta(
  candidate: NativeDropCandidateDebug,
) {
  return candidate.rawDeltaPx ?? Number.POSITIVE_INFINITY;
}

export function selectNativeDropCandidate(
  candidates: NativeDropCandidateDebug[],
): NativeDropCandidateDebug | null {
  return (
    candidates
      .filter(
        (candidate) =>
          candidate.isOverTimeline && candidate.dropSeconds != null,
      )
      .sort((a, b) => {
        const aDelta = getNativeCandidatePointerDelta(a);
        const bDelta = getNativeCandidatePointerDelta(b);

        if (aDelta !== bDelta) {
          return aDelta - bDelta;
        }

        return b.score - a.score;
      })[0] ?? null
  );
}

export function isAudioDeviceVisibleForBackend(
  device: Pick<AudioDeviceDescriptor, "backend">,
  selectedBackend: AudioBackendKind | null,
) {
  return (
    (selectedBackend === null && device.backend !== "asio") ||
    device.backend === selectedBackend
  );
}

export function formatAudioRouteLabel(route: string, t: TFunc) {
  if (route === "inherit") {
    return t("trackHeader.inherited", {
      defaultValue: "Inherited (Folder)",
    });
  }

  if (route === "master") {
    return t("trackHeader.master", { defaultValue: "Master" });
  }

  if (route === "monitor") {
    return t("trackHeader.monitor", { defaultValue: "Monitor" });
  }

  if (route.startsWith("ext:")) {
    const channelPart = route.slice(4);
    if (channelPart.includes("-")) {
      const [left, right] = channelPart
        .split("-")
        .map((value) => Number(value) + 1);
      return t("trackHeader.extOutStereo", {
        left,
        right,
        defaultValue: `Out ${left}/${right}`,
      });
    }

    const channel = Number(channelPart) + 1;
    return t("trackHeader.extOutMono", {
      channel,
      defaultValue: `Out ${channel}`,
    });
  }

  return route;
}

export function filterOutputChannelsForOutputCount(
  channels: readonly number[],
  outputChannelCount: number,
) {
  const channelCount = Math.max(
    1,
    Math.min(64, Math.floor(outputChannelCount) || 1),
  );

  return Array.from(
    new Set(
      channels
        .map((channel) => Math.floor(channel))
        .filter(
          (channel) =>
            Number.isFinite(channel) &&
            channel >= 0 &&
            channel < channelCount,
        ),
    ),
  ).sort((left, right) => left - right);
}

export function normalizeEnabledOutputChannelsForOutputCount(
  channels: readonly number[],
  outputChannelCount: number,
  fallbackChannels: readonly number[] = [0, 1],
) {
  const normalizedChannels = filterOutputChannelsForOutputCount(
    channels,
    outputChannelCount,
  );
  if (normalizedChannels.length > 0) {
    return normalizedChannels;
  }

  const normalizedFallback = filterOutputChannelsForOutputCount(
    fallbackChannels,
    outputChannelCount,
  );
  return normalizedFallback.length > 0 ? normalizedFallback : [0];
}

/**
 * The output channels the track/feature route selectors offer. On a network
 * guest the host's `enabledOutputChannels` are the truth: they were already
 * fitted to the HOST's device, and this device's own (an iPad has 2 outputs)
 * says nothing about them. Filtering them by the local count hid every route
 * past Out 1/2, so a host routing a track to Out 3/4 never showed up there.
 */
export function routingOutputChannels(
  enabledChannels: readonly number[],
  localOutputChannelCount: number,
  hostOwnsDevice: boolean,
) {
  return normalizeEnabledOutputChannelsForOutputCount(
    enabledChannels,
    hostOwnsDevice ? 64 : localOutputChannelCount,
  );
}

export function buildAudioRoutingOptions(enabledChannels: number[], t: TFunc) {
  const channels = Array.from(new Set(enabledChannels)).sort(
    (left, right) => left - right,
  );
  const options = [
    { value: "master", label: formatAudioRouteLabel("master", t) },
    { value: "monitor", label: formatAudioRouteLabel("monitor", t) },
  ];

  for (let index = 0; index < channels.length; index += 1) {
    const channel = channels[index];
    const nextChannel = channels[index + 1];
    if (nextChannel === channel + 1) {
      const stereoRoute = `ext:${channel}-${nextChannel}`;
      options.push({
        value: stereoRoute,
        label: formatAudioRouteLabel(stereoRoute, t),
      });
    }
    const monoRoute = `ext:${channel}`;
    options.push({
      value: monoRoute,
      label: formatAudioRouteLabel(monoRoute, t),
    });
  }

  return options;
}

export function formatMidiBinding(binding: MidiBinding) {
  const channel = (binding.status & 0x0f) + 1;
  const statusType = binding.status & 0xf0;

  if (binding.isCc || statusType === 0xb0) {
    return `CC ${binding.data1} (Ch ${channel})`;
  }

  if (statusType === 0x90 || statusType === 0x80) {
    const noteIndex = binding.data1 % 12;
    const octave = Math.floor(binding.data1 / 12) - 1;
    const noteName = MIDI_NOTE_NAMES[noteIndex] ?? `Note ${binding.data1}`;
    const noteLabel = `${noteName}${octave}`;
    const prefix = statusType === 0x80 ? "Note Off" : "Note On";
    return `${prefix} ${binding.data1} (${noteLabel}) (Ch ${channel})`;
  }

  return `Status 0x${binding.status.toString(16).toUpperCase().padStart(2, "0")} / Data1 ${binding.data1} (Ch ${channel})`;
}

export function findMidiMappingKeyForMessage(
  midiMappings: AppSettings["midiMappings"],
  message: { status: number; data1: number },
) {
  return (
    Object.entries(midiMappings).find(
      ([, binding]) =>
        binding.status === message.status && binding.data1 === message.data1,
    )?.[0] ?? null
  );
}

/**
 * El nombre del fichero al que apunta una ruta de asset.
 *
 * Un `content://` de Android (el import por referencia) NO se puede cortar por
 * `/` como una ruta: su último segmento es el id del documento, codificado
 * (`primary%3ADownload%2FRey%20de%20Reyes%2FAlto.wav`). Cortarlo así es lo que
 * dejó en el teléfono pistas llamadas `Reyes%20-%20Mar…` y clips
 * `Primary 3adownload 2frey…`. Hay que decodificar el id y quedarse con su
 * último componente, que es lo mismo que hace `document_display_name` en Rust.
 */
export function libraryAssetFileName(filePath: string) {
  if (/^content:\/\//i.test(filePath)) {
    return contentUriDisplayName(filePath);
  }
  return filePath.split(/[\\/]/).at(-1) ?? filePath;
}

function contentUriDisplayName(uri: string) {
  const segment = uri.split("/").at(-1) ?? uri;
  let documentId = segment;
  try {
    documentId = decodeURIComponent(segment);
  } catch {
    // Un `%` suelto no puede tumbar el nombre de una pista: se usa tal cual.
  }
  // Los ids son `<raíz>:<ruta>`. Se parte por los primeros dos puntos para que
  // un nombre que los lleve de verdad los conserve (ext4 los admite).
  const colon = documentId.indexOf(":");
  const path = colon >= 0 ? documentId.slice(colon + 1) : documentId;
  const name = path.split(/[\\/]/).at(-1)?.trim();
  return name || documentId;
}
/**
 * Nombre de un clip en la vista compacta: el fichero sin extensión.
 *
 * Pasa por `libraryAssetFileName` y no parte la ruta por su cuenta: un audio
 * importado sin copiar en Android guarda un `content://`, y su último trozo es
 * el id codificado del documento. La vista compacta lo partía a mano y los
 * clips salían como `primary%3ADownload%2…` (reportado desde una Galaxy Tab A7).
 */
export function compactClipName(filePath: string | undefined, fallback: string) {
  if (!filePath) return fallback;
  return libraryAssetFileName(filePath).replace(/\.[^.]+$/, "") || fallback;
}

export function resolveNativeAudioImportPayloads(files: File[]) {
  const payloads = files
    .map((file) => {
      const sourcePath = (file as NativeDroppedFile).path?.trim();
      if (!sourcePath) {
        return null;
      }

      return {
        fileName: file.name,
        sourcePath,
      };
    })
    .filter(
      (payload): payload is { fileName: string; sourcePath: string } =>
        payload !== null,
    );

  return payloads.length === files.length ? payloads : null;
}

export function humanizeLibraryTrackName(filePath: string) {
  return (
    // NFC-normalize first so a decomposed accent ("a" + U+0301, the form macOS
    // filesystems hand back) collapses into a single precomposed letter ("á").
    // Otherwise the bare combining mark survives splitting/casing and renders as
    // a missing glyph on the timeline canvas.
    libraryAssetFileName(filePath)
      .normalize("NFC")
      .replace(/\.[^.]+$/, "")
      // Split on runs that are neither letters (incl. accented, \p{L}) nor
      // digits, so "canción" stays whole instead of breaking on "ó".
      .split(/[^\p{L}\p{N}]+/u)
      .filter(Boolean)
      .map(
        (part) =>
          `${part.slice(0, 1).toUpperCase()}${part.slice(1).toLowerCase()}`,
      )
      .join(" ") || "Audio"
  );
}

export function clipDisplayName(clip: Pick<ClipSummary, "filePath" | "trackName">) {
  return humanizeLibraryTrackName(clip.filePath) || clip.trackName;
}

export async function waitForUiPaint() {
  await new Promise<void>((resolve) => {
    window.requestAnimationFrame(() => resolve());
  });
}

export function toClientPointFromNativePosition(position: {
  x: number;
  y: number;
}) {
  const scaleFactor = window.devicePixelRatio || 1;
  return {
    clientX: position.x / scaleFactor,
    clientY: position.y / scaleFactor,
  };
}

export function nativeClientPointCandidates(
  position: { x: number; y: number },
  webviewPosition: { x: number; y: number } | null,
) {
  const scaleFactor = window.devicePixelRatio || 1;
  const candidates: NativeClientPointCandidate[] = [];

  const addCandidate = (
    label: NativeDropCoordinateMode,
    clientX: number,
    clientY: number,
  ) => {
    candidates.push({ label, clientX, clientY });
  };

  if (webviewPosition) {
    addCandidate(
      "minus-webview",
      position.x - webviewPosition.x,
      position.y - webviewPosition.y,
    );
    addCandidate(
      "minus-webview/dpr",
      (position.x - webviewPosition.x) / scaleFactor,
      (position.y - webviewPosition.y) / scaleFactor,
    );
  }

  addCandidate("raw", position.x, position.y);
  addCandidate("raw/dpr", position.x / scaleFactor, position.y / scaleFactor);

  return candidates;
}

export function describeNativeDropElement(element: HTMLElement | null) {
  if (!element) {
    return null;
  }

  const className =
    typeof element.className === "string" ? element.className.trim() : "";
  return `${element.tagName.toLowerCase()}${className ? `.${className.replace(/\s+/g, ".")}` : ""}`;
}

export function toNativeDropDebugRect(
  rect: DOMRect | null,
): NativeDropDebugRect | null {
  if (!rect) {
    return null;
  }

  return {
    left: rect.left,
    right: rect.right,
    top: rect.top,
    bottom: rect.bottom,
    width: rect.width,
    height: rect.height,
  };
}

export function formatMusicalPosition(
  seconds: number,
  song: SongView | null | undefined,
) {
  return getCumulativeMusicalPosition(
    seconds,
    buildSongTempoRegions(song),
    getSongBaseBpm(song),
    getSongBaseTimeSignature(song),
  ).display;
}

export function formatClock(seconds: number) {
  const safeSeconds = Math.max(0, seconds);
  const minutes = Math.floor(safeSeconds / 60);
  const secondsRemainder = safeSeconds - minutes * 60;
  return `${String(minutes).padStart(2, "0")}:${secondsRemainder.toFixed(3).padStart(6, "0")}`;
}

export function formatCompactTime(seconds: number) {
  const safeSeconds = Math.max(0, seconds);
  const minutes = Math.floor(safeSeconds / 60);
  const remainder = Math.floor(safeSeconds % 60);
  return `${minutes}:${String(remainder).padStart(2, "0")}`;
}

export function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value));
}

export function keyboardDigit(eventCodeOrEvent: string | KeyboardEvent) {
  // event.code path: "Digit1" / "Numpad1" — works for plain number keys but
  // breaks for Shift+Numpad because Windows toggles NumLock under Shift and
  // browsers then report "End"/"Home"/"ArrowDown" etc. as the code.
  //
  // event.key fallback: when given the whole KeyboardEvent we also accept
  // the resolved key character, which is "1".."9" regardless of which
  // physical key (main row or numpad) produced it and regardless of NumLock
  // state. This covers Shift+Numpad on every layout we care about.
  const code =
    typeof eventCodeOrEvent === "string"
      ? eventCodeOrEvent
      : eventCodeOrEvent.code;
  const codeMatch = code.match(/^(?:Digit|Numpad)(\d)$/);
  if (codeMatch) {
    return Number(codeMatch[1]);
  }

  if (typeof eventCodeOrEvent !== "string") {
    const key = eventCodeOrEvent.key;
    if (key.length === 1 && key >= "0" && key <= "9") {
      return Number(key);
    }

    if (eventCodeOrEvent.location === KeyboardEvent.DOM_KEY_LOCATION_NUMPAD) {
      const navigationDigit =
        NUMPAD_NAVIGATION_DIGITS[code] ?? NUMPAD_NAVIGATION_DIGITS[key];
      if (navigationDigit !== undefined) {
        return navigationDigit;
      }
    }
  }

  return null;
}

export function isTextEntryTarget(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) {
    return false;
  }

  if (target.isContentEditable || target.tagName === "TEXTAREA") {
    return true;
  }

  if (target.tagName !== "INPUT") {
    return false;
  }

  const textEntryTypes = new Set([
    "",
    "email",
    "password",
    "search",
    "number",
    "tel",
    "text",
    "url",
  ]);

  return textEntryTypes.has((target as HTMLInputElement).type.toLowerCase());
}

/** 0-based position a number key stands for: 1 is the first item, as on the
 * Live cards and in MIDI, and 0, right after 9, is the tenth. */
const numberKeyIndex = (digit: number) => (digit + 9) % 10;

/** Number keys only reach the sections of one song; cues (Build, All In…)
 * are not jump targets, as in the MIDI `jump_marker_N` actions. */
export function resolveMarkerShortcut(
  markers: SectionMarkerSummary[],
  digit: number,
  region: Pick<SongRegionSummary, "startSeconds" | "endSeconds"> | null,
) {
  return (
    markers
      .filter(
        (marker) =>
          markerCategory(marker) === "section" &&
          (!region ||
            (marker.startSeconds >= region.startSeconds &&
              marker.startSeconds < region.endSeconds)),
      )
      .sort((left, right) => left.startSeconds - right.startSeconds)
      .at(numberKeyIndex(digit)) ?? null
  );
}

export function resolveRegionShortcut(
  regions: SongRegionSummary[],
  digit: number,
) {
  return (
    [...regions]
      .sort((left, right) => left.startSeconds - right.startSeconds)
      .at(numberKeyIndex(digit)) ?? null
  );
}

export function buildVisibleTracks(
  song: SongView,
  collapsedFolders: Set<string>,
) {
  const visibility = new Map<string, boolean>();

  for (const track of song.tracks) {
    const parentId = track.parentTrackId ?? null;
    if (!parentId) {
      visibility.set(track.id, true);
      continue;
    }

    const parentVisible = visibility.get(parentId) ?? true;
    const isParentCollapsed = collapsedFolders.has(parentId);
    visibility.set(track.id, parentVisible && !isParentCollapsed);
  }

  return song.tracks.filter((track) => visibility.get(track.id));
}

export function findPreviousFolderTrack(song: SongView, trackId: string) {
  const index = song.tracks.findIndex((track) => track.id === trackId);
  if (index <= 0) {
    return null;
  }

  for (let cursor = index - 1; cursor >= 0; cursor -= 1) {
    const track = song.tracks[cursor];
    if (track.kind === "folder") {
      return track;
    }
  }

  return null;
}

export function findTrack(song: SongView | null, trackId: string | null) {
  if (!song || !trackId) {
    return null;
  }

  return song.tracks.find((track) => track.id === trackId) ?? null;
}

export function findClip(song: SongView | null, clipId: string | null) {
  if (!song || !clipId) {
    return null;
  }

  return song.clips.find((clip) => clip.id === clipId) ?? null;
}

export function findSection(song: SongView | null, sectionId: string | null) {
  if (!song || !sectionId) {
    return null;
  }

  return song.sectionMarkers.find((marker) => marker.id === sectionId) ?? null;
}

export function trackChildrenCount(song: SongView, trackId: string) {
  return song.tracks.filter((track) => track.parentTrackId === trackId).length;
}

function sameFadeCurve(
  left: { x: number; y: number } | null | undefined,
  right: { x: number; y: number } | null | undefined,
) {
  return (left?.x ?? 0.5) === (right?.x ?? 0.5) && (left?.y ?? 0.5) === (right?.y ?? 0.5);
}

function isClipStructurallyEqual(left: ClipSummary, right: ClipSummary) {
  return (
    left.id === right.id &&
    left.trackId === right.trackId &&
    left.waveformKey === right.waveformKey &&
    left.isMissing === right.isMissing &&
    left.timelineStartSeconds === right.timelineStartSeconds &&
    left.sourceStartSeconds === right.sourceStartSeconds &&
    left.sourceWindowDurationSeconds === right.sourceWindowDurationSeconds &&
    left.sourceDurationSeconds === right.sourceDurationSeconds &&
    left.durationSeconds === right.durationSeconds &&
    left.color === right.color &&
    left.gain === right.gain &&
    // Sin esto el timeline se quedaba con el clip sin fades: no se pintaban y
    // el asa arrastraba desde el valor viejo, borrando el otro fade.
    (left.fadeInSeconds ?? 0) === (right.fadeInSeconds ?? 0) &&
    (left.fadeOutSeconds ?? 0) === (right.fadeOutSeconds ?? 0) &&
    sameFadeCurve(left.fadeInCurve, right.fadeInCurve) &&
    sameFadeCurve(left.fadeOutCurve, right.fadeOutCurve) &&
    // La onda pinta según el modo de canal: sin esto, volver a Estéreo
    // reutilizaba el clip viejo y seguía pintando un solo canal.
    (left.channelMode ?? "stereo") === (right.channelMode ?? "stereo")
  );
}

export function buildMemoizedClipsByTrack(
  song: SongView,
  current: Record<string, ClipSummary[]>,
): Record<string, ClipSummary[]> {
  const nextBuckets = Object.fromEntries(
    song.tracks.map((track) => [track.id, [] as ClipSummary[]]),
  );

  for (const clip of song.clips) {
    nextBuckets[clip.trackId] ??= [];
    nextBuckets[clip.trackId].push(clip);
  }

  let hasChanged =
    Object.keys(current).length !== Object.keys(nextBuckets).length;
  const nextClipsByTrack: Record<string, ClipSummary[]> = {};

  for (const track of song.tracks) {
    const nextTrackClips = nextBuckets[track.id] ?? [];
    const currentTrackClips = current[track.id] ?? [];
    const canReuseTrackClips =
      nextTrackClips.length === currentTrackClips.length &&
      nextTrackClips.every((clip, index) =>
        isClipStructurallyEqual(clip, currentTrackClips[index]),
      );

    nextClipsByTrack[track.id] = canReuseTrackClips
      ? currentTrackClips
      : nextTrackClips;
    if (!canReuseTrackClips) {
      hasChanged = true;
    }
  }

  return hasChanged ? nextClipsByTrack : current;
}

function isSameClipPlacement(left: ClipSummary, right: ClipSummary) {
  return (
    left.trackId === right.trackId &&
    left.filePath === right.filePath &&
    Math.abs(left.timelineStartSeconds - right.timelineStartSeconds) < 0.0001 &&
    Math.abs(left.sourceStartSeconds - right.sourceStartSeconds) < 0.0001 &&
    Math.abs(left.durationSeconds - right.durationSeconds) < 0.0001
  );
}

export function mergeOptimisticClipsByTrack(
  clipsByTrack: Record<string, ClipSummary[]>,
  operations: OptimisticClipOperation[],
) {
  if (!operations.length) {
    return clipsByTrack;
  }

  const nextClipsByTrack: Record<string, ClipSummary[]> = Object.fromEntries(
    Object.entries(clipsByTrack).map(([trackId, clips]) => [
      trackId,
      [...clips],
    ]),
  );

  for (const operation of operations) {
    for (const clip of operation.clips) {
      const currentTrackClips = nextClipsByTrack[clip.trackId] ?? [];
      if (
        currentTrackClips.some((currentClip) =>
          isSameClipPlacement(currentClip, clip),
        )
      ) {
        continue;
      }

      nextClipsByTrack[clip.trackId] = [...currentTrackClips, clip].sort(
        (left, right) => left.timelineStartSeconds - right.timelineStartSeconds,
      );
    }
  }

  return nextClipsByTrack;
}

export function isTrackDescendant(
  song: SongView,
  candidateTrackId: string | null,
  trackId: string,
) {
  let cursor = candidateTrackId;

  while (cursor) {
    if (cursor === trackId) {
      return true;
    }

    cursor = findTrack(song, cursor)?.parentTrackId ?? null;
  }

  return false;
}

export function isInteractiveTimelineTarget(target: EventTarget | null) {
  return target instanceof HTMLElement
    ? Boolean(
        target.closest(
          ".lt-marker-hotspot, .lt-track-header, .lt-inline-menu, .lt-context-menu, button, input, select, textarea, label",
        ),
      )
    : false;
}

export function isTimelineZoomTarget(target: EventTarget | null) {
  return target instanceof HTMLElement
    ? Boolean(
        target.closest(
          ".lt-ruler-track, .lt-ruler-content, .lt-ruler-canvas, .lt-ruler-canvas-overlay, .lt-track-list, .lt-track-list-dropzone, .lt-track-lane-row, .lt-track-header-row, .lt-track-lane, .lt-track-canvas-layer, .lt-track-canvas-background, .lt-track-canvas, .lt-track-canvas-overlay",
        ),
      )
    : false;
}

/**
 * Format a BPM value for the editable tempo input in the topbar. The
 * raw effective BPM coming from the engine can be a long irrational
 * float (e.g. after a varispeed or after a tempo marker interpolation)
 * which renders ugly when stringified directly. We display:
 *   - integers as is (`120`)
 *   - non-integers rounded to 2 decimals (`96.41`)
 * The user can still type any precision they want; this formatter
 * only controls how the engine value is reflected back when the
 * input is not being edited.
 */
export function formatBpmDraft(bpm: number): string {
  if (!Number.isFinite(bpm)) return "";
  if (Number.isInteger(bpm)) return String(bpm);
  return bpm.toFixed(2);
}

export function isTrackInfoScrollTarget(target: EventTarget | null) {
  return target instanceof HTMLElement
    ? Boolean(target.closest(".lt-track-header"))
    : false;
}

export function rulerClientXToSeconds(
  clientX: number,
  element: HTMLElement,
  cameraX: number,
  durationSeconds: number,
  pixelsPerSecond: number,
) {
  const bounds = element.getBoundingClientRect();
  const viewportWidth = element.offsetWidth || bounds.width;
  const viewportX = clamp(
    clientXToLocalX(clientX, bounds, element.offsetWidth),
    0,
    viewportWidth,
  );
  return clamp(
    screenXToSeconds(viewportX, cameraX, pixelsPerSecond),
    0,
    Math.max(0, durationSeconds),
  );
}

export function lanePointerToClip(
  clips: ClipSummary[],
  element: HTMLElement,
  clientX: number,
  cameraX: number,
  pixelsPerSecond: number,
) {
  const bounds = element.getBoundingClientRect();
  const viewportWidth = element.offsetWidth || bounds.width;
  const pointerX = clamp(
    clientXToLocalX(clientX, bounds, element.offsetWidth),
    0,
    viewportWidth,
  );

  for (let index = clips.length - 1; index >= 0; index -= 1) {
    const clip = clips[index];
    const clipLeft = secondsToScreenX(
      clip.timelineStartSeconds,
      cameraX,
      pixelsPerSecond,
    );
    const clipWidth = Math.max(clip.durationSeconds * pixelsPerSecond, 28);

    if (pointerX >= clipLeft && pointerX <= clipLeft + clipWidth) {
      return clip;
    }
  }

  return null;
}
