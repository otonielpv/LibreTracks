import {
  clamp,
  clientXToLocalX,
  localXToClientX,
  screenXToSeconds,
  secondsToScreenX,
} from "../timeline/timelineMath";

export const LIBRARY_ASSET_DRAG_MIME = "application/libretracks-library-assets";

const SUPPORTED_AUDIO_EXTENSIONS = new Set(["wav", "mp3", "flac", "ogg", "aiff", "aif", "m4a"]);

// Video files go to the video feature (features/transport/video), never to the
// audio importer: a video dropped on an audio track must not become an audio
// clip. Keep in step with VIDEO_FILE_EXTENSIONS in libretracks-core.
export const SUPPORTED_VIDEO_EXTENSIONS = new Set([
  "mp4",
  "m4v",
  "mov",
  "mkv",
  "webm",
  "avi",
  "mpg",
  "mpeg",
]);

export function isVideoFilePath(path: string): boolean {
  return SUPPORTED_VIDEO_EXTENSIONS.has(fileExtension(pathFileName(path)));
}

// Reaper / Ableton project files: dropping one imports it as a song, like a
// .ltpkg. Single-file only (mixing with audio/other files is rejected).
const EXTERNAL_PROJECT_EXTENSIONS = new Set(["rpp", "als"]);

/** Cue files (plan cue-library): MIDI, Ableton clips and `.ltcues`. `.als` is
 * a cue file only when dropped where cues are wanted (D12). */
const CUE_FILE_EXTENSIONS = new Set(["mid", "midi", "alc", "ltcues"]);

export function isCueFilePath(path: string, destination?: "cues"): boolean {
  const extension = fileExtension(pathFileName(path));
  return CUE_FILE_EXTENSIONS.has(extension) || (destination === "cues" && extension === "als");
}

/** True for file names the compact + DAW drop pipelines actually
 * accept (any supported audio extension, a LibreTracks package, or a
 * Reaper/Ableton project). Used to reject unsupported drops at the entry
 * point so the user doesn't see misleading "imported" feedback for files
 * we'd silently drop on the floor. */
export function isAcceptedDroppedFileName(name: string): boolean {
  const dot = name.lastIndexOf(".");
  if (dot < 0) return false;
  const ext = name.slice(dot + 1).toLowerCase();
  return (
    ext === "ltpkg" ||
    SUPPORTED_AUDIO_EXTENSIONS.has(ext) ||
    SUPPORTED_VIDEO_EXTENSIONS.has(ext) ||
    EXTERNAL_PROJECT_EXTENSIONS.has(ext) ||
    CUE_FILE_EXTENSIONS.has(ext)
  );
}

/**
 * Layout for a library folder dropped on the timeline. A folder is a set of
 * stems meant to play together, so it defaults to one track per asset wherever
 * it lands — the inverse of a loose multi-asset drag, where dropping onto a
 * track means "chain these here". Ctrl/Cmd flips it for a folder of
 * consecutive takes.
 */
export function resolveFolderDropLayout(
  ctrlKey: boolean,
  metaKey: boolean,
): "horizontal" | "vertical" {
  return ctrlKey || metaKey ? "horizontal" : "vertical";
}

/**
 * Width of the song created from a dropped folder. Stacked stems all start
 * together so the longest one defines the end; chained takes run end to end.
 */
export function resolveFolderSongDurationSeconds(
  durations: number[],
  layout: "horizontal" | "vertical",
): number {
  if (layout === "horizontal") {
    return durations.reduce((total, duration) => total + duration, 0);
  }

  return durations.reduce((longest, duration) => Math.max(longest, duration), 0);
}

/**
 * The songs a folder drop would collide with, given the span the new song
 * needs. Empty means the drop fits.
 *
 * This is a real interval-overlap test, deliberately NOT
 * `getSongRegionAtPosition`: that helper resolves the *nearest* song (it falls
 * back to the previous song, then to the first one), so it answers "which song
 * does this position belong to" and never returns null once any song exists —
 * which made every drop look like it landed inside a song.
 *
 * Touching edges are allowed: a song ending exactly where the new one starts
 * does not overlap, so a folder can be dropped flush against the end of the
 * previous song as long as the whole span is clear.
 */
export function findOverlappingSongs<
  T extends { startSeconds: number; endSeconds: number },
>(regions: readonly T[], startSeconds: number, endSeconds: number): T[] {
  return regions.filter(
    (region) => startSeconds < region.endSeconds && endSeconds > region.startSeconds,
  );
}

export type ExternalDropKind =
  | "package"
  | "external"
  | "audio"
  | "video"
  | "cues"
  | "mixed"
  | "unsupported"
  | "unknown";

export type ExternalDropPreview = {
  kind: ExternalDropKind;
  seconds: number;
  previewLeftPx?: number;
  previewClientX?: number;
  rawSeconds?: number;
  snappedSeconds?: number;
  snapApplied?: boolean;
};

export function resolveExternalDropGuideLeft(
  preview: ExternalDropPreview,
  trackLayersBounds:
    | (Pick<DOMRect, "left"> &
        Partial<Pick<DOMRect, "width">> & { layoutWidth?: number })
    | null,
  fallbackLeft: number,
) {
  if (preview.snapApplied) {
    return Math.round(fallbackLeft);
  }

  if (preview.previewClientX != null && trackLayersBounds) {
    return "width" in trackLayersBounds && trackLayersBounds.layoutWidth
      ? clientXToLocalX(
          preview.previewClientX,
          {
            left: trackLayersBounds.left,
            width: trackLayersBounds.width ?? trackLayersBounds.layoutWidth,
          },
          trackLayersBounds.layoutWidth,
        )
      : preview.previewClientX - trackLayersBounds.left;
  }

  return preview.previewLeftPx ?? fallbackLeft;
}

export function buildTimelineDropPreviewGeometry(args: {
  clientX: number;
  viewportLeft: number;
  viewportWidth: number;
  viewportLayoutWidth?: number;
  cameraX: number;
  pixelsPerSecond: number;
  snappedSeconds: number;
  snapEnabled: boolean;
}) {
  const viewportBounds = {
    left: args.viewportLeft,
    width: args.viewportWidth,
  };
  const viewportLayoutWidth = args.viewportLayoutWidth ?? args.viewportWidth;
  const viewportX = clamp(
    clientXToLocalX(args.clientX, viewportBounds, args.viewportLayoutWidth),
    0,
    viewportLayoutWidth,
  );
  const rawSeconds = screenXToSeconds(viewportX, args.cameraX, args.pixelsPerSecond);
  const dropSeconds = args.snapEnabled ? args.snappedSeconds : rawSeconds;
  const rawLeftPx = clamp(
    secondsToScreenX(rawSeconds, args.cameraX, args.pixelsPerSecond),
    0,
    viewportLayoutWidth,
  );
  const snappedLeftPx = clamp(
    secondsToScreenX(args.snappedSeconds, args.cameraX, args.pixelsPerSecond),
    0,
    viewportLayoutWidth,
  );
  const previewLeftPx = args.snapEnabled ? Math.round(snappedLeftPx) : rawLeftPx;

  return {
    viewportX,
    rawSeconds,
    snappedSeconds: args.snappedSeconds,
    dropSeconds,
    rawLeftPx,
    rawClientX: localXToClientX(
      rawLeftPx,
      viewportBounds,
      args.viewportLayoutWidth,
    ),
    snappedLeftPx,
    snappedClientX: localXToClientX(
      snappedLeftPx,
      viewportBounds,
      args.viewportLayoutWidth,
    ),
    previewLeftPx,
    previewClientX: localXToClientX(
      previewLeftPx,
      viewportBounds,
      args.viewportLayoutWidth,
    ),
    snapApplied: args.snapEnabled,
  };
}

export type DroppedFileClassification = {
  kind: ExternalDropKind;
  files: File[];
  packageFile: File | null;
  externalFile: File | null;
  audioFiles: File[];
  /** Videos in the drop (kind "video", or "audio" with videos alongside). */
  videoFiles: File[];
  unsupportedFiles: File[];
};

export type NativeDroppedPathClassification =
  | {
      kind: "package";
      packagePath: string;
    }
  | {
      kind: "external";
      externalPath: string;
    }
  | {
      kind: "audio";
      audioPaths: string[];
      /** Videos dropped together with the audio: imported as video clips. */
      videoPaths?: string[];
    }
  | {
      kind: "video";
      videoPaths: string[];
    }
  | {
      kind: "cues";
      cuePaths: string[];
    }
  | {
      kind: "mixed";
      paths: string[];
    }
  | {
      kind: "unsupported";
      paths: string[];
    };

function getTransferTypes(dataTransfer: DataTransfer | null) {
  return Array.from(dataTransfer?.types ?? []);
}

function hasTransferType(dataTransfer: DataTransfer | null, value: string) {
  return getTransferTypes(dataTransfer).includes(value);
}

function fileExtension(fileName: string) {
  const lastDotIndex = fileName.lastIndexOf(".");
  if (lastDotIndex < 0 || lastDotIndex === fileName.length - 1) {
    return "";
  }

  return fileName.slice(lastDotIndex + 1).toLowerCase();
}

function pathFileName(path: string) {
  return path.split(/[\\/]/).at(-1) ?? path;
}

export function isInternalLibraryDrag(dataTransfer: DataTransfer | null) {
  if (!dataTransfer) {
    return false;
  }

  return hasTransferType(dataTransfer, LIBRARY_ASSET_DRAG_MIME) || hasTransferType(dataTransfer, "text/plain");
}

export function isExternalFileDrag(dataTransfer: DataTransfer | null) {
  if (!dataTransfer || isInternalLibraryDrag(dataTransfer)) {
    return false;
  }

  return hasTransferType(dataTransfer, "Files");
}

export function getDroppedFiles(dataTransfer: DataTransfer | null) {
  const files = Array.from(dataTransfer?.files ?? []);
  if (files.length > 0) {
    return files;
  }

  return Array.from(dataTransfer?.items ?? [])
    .filter((item) => item.kind === "file")
    .map((item) => item.getAsFile())
    .filter((file): file is File => file !== null);
}

export function classifyDroppedFiles(files: File[]): DroppedFileClassification {
  const packageFiles: File[] = [];
  const externalFiles: File[] = [];
  const audioFiles: File[] = [];
  const videoFiles: File[] = [];
  const unsupportedFiles: File[] = [];

  for (const file of files) {
    const extension = fileExtension(file.name);
    if (extension === "ltpkg") {
      packageFiles.push(file);
      continue;
    }

    if (SUPPORTED_VIDEO_EXTENSIONS.has(extension)) {
      videoFiles.push(file);
      continue;
    }

    if (EXTERNAL_PROJECT_EXTENSIONS.has(extension)) {
      externalFiles.push(file);
      continue;
    }

    if (SUPPORTED_AUDIO_EXTENSIONS.has(extension)) {
      audioFiles.push(file);
      continue;
    }

    unsupportedFiles.push(file);
  }

  if (
    packageFiles.length === 1 &&
    externalFiles.length === 0 &&
    audioFiles.length === 0 &&
    unsupportedFiles.length === 0 &&
    files.length === 1
  ) {
    return {
      kind: "package",
      files,
      packageFile: packageFiles[0],
      externalFile: null,
      audioFiles: [],
      videoFiles: [],
      unsupportedFiles: [],
    };
  }

  if (
    externalFiles.length === 1 &&
    packageFiles.length === 0 &&
    audioFiles.length === 0 &&
    unsupportedFiles.length === 0 &&
    files.length === 1
  ) {
    return {
      kind: "external",
      files,
      packageFile: null,
      externalFile: externalFiles[0],
      audioFiles: [],
      videoFiles: [],
      unsupportedFiles: [],
    };
  }

  if (packageFiles.length > 0 || externalFiles.length > 0) {
    return {
      kind: "mixed",
      files,
      packageFile: packageFiles[0] ?? null,
      externalFile: externalFiles[0] ?? null,
      audioFiles,
      videoFiles,
      unsupportedFiles,
    };
  }

  if ((audioFiles.length > 0 || videoFiles.length > 0) && unsupportedFiles.length === 0) {
    return {
      kind: audioFiles.length > 0 ? "audio" : "video",
      files,
      packageFile: null,
      externalFile: null,
      audioFiles,
      videoFiles,
      unsupportedFiles: [],
    };
  }

  return {
    kind: "unsupported",
    files,
    packageFile: null,
    externalFile: null,
    audioFiles,
    videoFiles,
    unsupportedFiles,
  };
}

/**
 * Real paths of dropped DOM files, or null if any of them lacks one. WebView2
 * usually hands DOM drops without paths; the native Tauri drop event carries
 * them.
 */
export function droppedFilePaths(files: File[]): string[] | null {
  const paths = files.map((file) => (file as File & { path?: string }).path?.trim() ?? "");
  return paths.every(Boolean) ? paths : null;
}

export function classifyDroppedPaths(
  paths: string[],
  /** Where the drop landed, when it is somewhere cues are wanted (D12). */
  destination?: "cues",
): NativeDroppedPathClassification {
  const cuePaths = paths.filter((path) => isCueFilePath(path, destination));
  if (cuePaths.length > 0) {
    return cuePaths.length === paths.length
      ? { kind: "cues", cuePaths }
      : { kind: "mixed", paths };
  }
  const packagePaths: string[] = [];
  const externalPaths: string[] = [];
  const audioPaths: string[] = [];
  const videoPaths: string[] = [];
  const unsupportedPaths: string[] = [];

  for (const path of paths) {
    const extension = fileExtension(pathFileName(path));
    if (extension === "ltpkg") {
      packagePaths.push(path);
      continue;
    }

    if (SUPPORTED_VIDEO_EXTENSIONS.has(extension)) {
      videoPaths.push(path);
      continue;
    }

    if (EXTERNAL_PROJECT_EXTENSIONS.has(extension)) {
      externalPaths.push(path);
      continue;
    }

    if (SUPPORTED_AUDIO_EXTENSIONS.has(extension)) {
      audioPaths.push(path);
      continue;
    }

    unsupportedPaths.push(path);
  }

  if (
    packagePaths.length === 1 &&
    externalPaths.length === 0 &&
    audioPaths.length === 0 &&
    unsupportedPaths.length === 0 &&
    paths.length === 1
  ) {
    return {
      kind: "package",
      packagePath: packagePaths[0],
    };
  }

  if (
    externalPaths.length === 1 &&
    packagePaths.length === 0 &&
    audioPaths.length === 0 &&
    unsupportedPaths.length === 0 &&
    paths.length === 1
  ) {
    return {
      kind: "external",
      externalPath: externalPaths[0],
    };
  }

  if (packagePaths.length > 0 || externalPaths.length > 0) {
    return {
      kind: "mixed",
      paths,
    };
  }

  if (packagePaths.length === 0 && externalPaths.length === 0 && videoPaths.length > 0) {
    if (unsupportedPaths.length > 0) {
      return { kind: "unsupported", paths };
    }
    return audioPaths.length > 0
      ? { kind: "audio", audioPaths, videoPaths }
      : { kind: "video", videoPaths };
  }

  if (audioPaths.length > 0 && unsupportedPaths.length === 0) {
    return {
      kind: "audio",
      audioPaths,
    };
  }

  return {
    kind: "unsupported",
    paths,
  };
}
