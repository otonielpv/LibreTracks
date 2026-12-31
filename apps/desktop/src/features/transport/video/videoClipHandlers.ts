import {
  createTrack,
  deleteVideoAsset,
  deleteVideoClips,
  duplicateVideoClips,
  extractVideoAudio,
  getSongView,
  importVideoFiles,
  moveVideoClip,
  pickAndAddVideos,
  placeVideoClips,
  splitVideoClips,
  trimVideoClip,
  updateVideoClip,
  type DeviceVideoImportDone,
  type VideoPickSource,
  type SkippedImport,
  type SongView,
  type TransportSnapshot,
  type VideoAssetSummary,
  type VideoClipProps,
  type VideoClipSummary,
  type VideoFit,
} from "../desktopApi";
import { confirmDialog } from "../../../shared/dialog/dialogService";
import { decideVideoAudioExtraction } from "./videoAudioExtraction";
import { useVideoStore } from "./videoStore";
import { recordProductEvent } from "../../telemetry/telemetry";
import { observeCommand } from "../../telemetry/operationTelemetry";

/**
 * Handlers for video: importing files, placing them on the timeline and every
 * clip edit (move, trim, fades, fit, colour, split, duplicate, delete).
 *
 * Built once with `useMemo` by `useVideoFeature`, following the repo's rule
 * that a feature brings its own module and the transport monolith only calls
 * into it. Volatile state (the song, the playhead) is read through getters so
 * the factory never has to be recreated.
 */
export type VideoClipHandlerDeps = {
  runAction: (action: () => Promise<void>) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setStatus: (message: string) => void;
  translate: (key: string, options?: Record<string, unknown>) => string;
  getSong: () => SongView | null;
  /** Reload the video library list after an import. */
  refreshVideoAssets: () => Promise<void>;
  /** Report files an import left out, like the audio importer does. */
  reportSkipped: (skipped: SkippedImport[]) => void;
  /** Called after the session's first video clip is created (paso 10 opens
   * the display wizard from here when no output is configured). */
  onFirstVideoClip: () => void;
  /** Whether to extract the audio of `count` just-placed videos with sound
   * (paso 11). Defaults to asking, or the remembered answer. */
  decideAudioExtraction?: (count: number) => Promise<boolean>;
  /** Decoding a video's sound needs libmpv: false on phones, where the
   * question is never asked (plan video-mobile, paso 09 §2). */
  canExtractAudio?: boolean;
  /** Asks before taking videos out of the library. Defaults to the app's
   * confirm dialog. */
  confirm?: (message: string) => Promise<boolean>;
};

export type VideoPlacement = { seconds: number; trackId: string | null };

function findClip(song: SongView | null, clipId: string): VideoClipSummary | null {
  return song?.videoClips?.find((clip) => clip.id === clipId) ?? null;
}

function propsOf(clip: VideoClipSummary): VideoClipProps {
  return {
    fadeInSeconds: clip.fadeInSeconds ?? null,
    fadeOutSeconds: clip.fadeOutSeconds ?? null,
    fit: clip.fit ?? null,
    color: clip.color ?? null,
  };
}

export function createVideoClipHandlers(deps: VideoClipHandlerDeps) {
  const {
    runAction,
    applyPlaybackSnapshot,
    setStatus,
    translate: t,
    getSong,
    refreshVideoAssets,
    reportSkipped,
    onFirstVideoClip,
    decideAudioExtraction = decideVideoAudioExtraction,
    canExtractAudio = true,
    confirm = confirmDialog,
  } = deps;

  const songHasVideo = () => (getSong()?.videoClips?.length ?? 0) > 0;

  /** Place already-imported assets back to back from `placement`. */
  const placeAssets = async (assets: VideoAssetSummary[], placement: VideoPlacement) => {
    if (!assets.length) return;
    const hadVideo = songHasVideo();
    const clipIdsBefore = new Set((getSong()?.videoClips ?? []).map((clip) => clip.id));
    const snapshot = await placeVideoClips(
      assets.map((asset) => ({
        filePath: asset.filePath,
        durationSeconds: asset.info.durationSeconds,
      })),
      placement.seconds,
      placement.trackId,
    );
    applyPlaybackSnapshot(snapshot);
    recordProductEvent("feature_video");
    setStatus(t("transport.video.placed", { count: assets.length }));
    if (!hadVideo) {
      onFirstVideoClip();
    }
    // Asked after the placement's own action has finished, so the question
    // never holds up the timeline.
    const withSound = new Set(assets.filter((asset) => asset.info.hasAudio).map((asset) => asset.filePath));
    if (withSound.size && canExtractAudio) {
      void offerAudioExtraction(clipIdsBefore, withSound);
    }
  };

  /** Decode a video clip's audio onto a new audio track below it. */
  const extractAudio = (clipId: string) =>
    runAction(async () => {
      const store = useVideoStore.getState();
      store.setAudioExtraction(clipId, 0);
      setStatus(t("transport.video.audio.extracting"));
      try {
        applyPlaybackSnapshot(await extractVideoAudio(clipId));
        setStatus(t("transport.video.audio.extracted"));
      } finally {
        useVideoStore.getState().setAudioExtraction(clipId, null);
      }
    });

  const offerAudioExtraction = async (clipIdsBefore: Set<string>, withSound: Set<string>) => {
    let song: SongView | null = null;
    try {
      song = await getSongView();
    } catch {
      return;
    }
    const placed = (song?.videoClips ?? []).filter(
      (clip) => !clipIdsBefore.has(clip.id) && withSound.has(clip.filePath),
    );
    if (!placed.length || !(await decideAudioExtraction(placed.length))) return;
    for (const clip of placed) {
      await extractAudio(clip.id);
    }
  };

  /** Analyse and register dropped/picked videos; with a placement, also put
   * them on the timeline. The analysis runs in the backend off the session
   * lock, so the UI stays live while it works. */
  const importVideoPaths = (paths: string[], placement: VideoPlacement | null) => {
    if (!paths.length) return;
    setStatus(t("transport.video.analyzing", { count: paths.length }));
    void runAction(async () => {
      const result = await importVideoFiles(paths);
      reportSkipped(result.skipped);
      await refreshVideoAssets();
      if (!result.assets.length) return;
      recordProductEvent("feature_video");
      if (placement) {
        await placeAssets(result.assets, placement);
      } else {
        setStatus(t("transport.video.imported", { count: result.assets.length }));
      }
    });
  };

  /** The clip's video has a sound track (as import found it). */
  const clipHasAudio = (clip: VideoClipSummary) =>
    useVideoStore.getState().assets.some((asset) => asset.filePath === clip.filePath && asset.info.hasAudio);

  /** Phone (plan video-mobile, paso 08 §3): pick videos on the device. The
   * backend asks about the size, copies them into the session on a worker
   * and answers with `video:device-import-done` → `finishDeviceImport`. */
  let pendingDevicePlacement: VideoPlacement | null = null;
  const addVideosFromDevice = (placement: VideoPlacement | null, source: VideoPickSource) => {
    void runAction(async () => {
      if (await pickAndAddVideos(source)) {
        pendingDevicePlacement = placement;
        setStatus(t("transport.video.copying"));
      }
    });
  };

  const finishDeviceImport = (done: DeviceVideoImportDone) => {
    const placement = pendingDevicePlacement;
    pendingDevicePlacement = null;
    observeCommand(
      "import_video_files",
      undefined,
      done.error ? { ok: false, error: done.error } : { ok: true, result: done.result },
    );
    if (done.error) {
      setStatus(done.error);
      return;
    }
    const result = done.result;
    if (!result) return;
    reportSkipped(result.skipped);
    void runAction(async () => {
      await refreshVideoAssets();
      if (!result.assets.length) return;
      recordProductEvent("feature_video");
      if (placement) {
        await placeAssets(result.assets, placement);
      } else {
        setStatus(t("transport.video.imported", { count: result.assets.length }));
      }
    });
  };

  const placeLibraryAssets = (assets: VideoAssetSummary[], placement: VideoPlacement) => {
    void runAction(async () => {
      await placeAssets(assets, placement);
    });
  };

  /** Take videos out of the session library. The ones still on the timeline
   * are kept (the backend refuses them too): delete their clips first. */
  const deleteLibraryAssets = async (assets: VideoAssetSummary[]) => {
    const unique = [...new Map(assets.map((asset) => [asset.filePath, asset])).values()];
    if (!unique.length) return;
    const usedPaths = new Set((getSong()?.videoClips ?? []).map((clip) => clip.filePath));
    const deletable = unique.filter((asset) => !usedPaths.has(asset.filePath));
    if (!deletable.length) {
      setStatus(t("transport.video.libraryDeleteInUse", { count: unique.length }));
      return;
    }
    const message =
      deletable.length === 1
        ? t("transport.confirm.deleteLibraryAsset", { name: deletable[0].fileName })
        : t("transport.confirm.deleteLibraryAssets", { count: deletable.length });
    if (!(await confirm(message))) return;
    await runAction(async () => {
      let next: VideoAssetSummary[] | null = null;
      for (const asset of deletable) {
        next = await deleteVideoAsset(asset.filePath);
      }
      if (next) useVideoStore.getState().setAssets(next);
      setStatus(
        deletable.length < unique.length
          ? t("transport.video.libraryDeletedSomeInUse", {
              count: deletable.length,
              inUse: unique.length - deletable.length,
            })
          : t("transport.video.libraryDeleted", { count: deletable.length }),
      );
    });
  };

  const moveClip = (clipId: string, startSeconds: number, targetTrackId: string | null) => {
    void runAction(async () => {
      applyPlaybackSnapshot(await moveVideoClip(clipId, startSeconds, targetTrackId));
      setStatus(t("transport.video.clipMoved"));
    });
  };

  const trimClip = (clipId: string, startSeconds: number, endSeconds: number) => {
    void runAction(async () => {
      applyPlaybackSnapshot(await trimVideoClip(clipId, startSeconds, endSeconds));
      setStatus(t("transport.video.clipTrimmed"));
    });
  };

  /** Change some of a clip's properties, keeping the rest. */
  const patchClip = (clipId: string, patch: Partial<VideoClipProps>) => {
    const clip = findClip(getSong(), clipId);
    if (!clip) return;
    void runAction(async () => {
      applyPlaybackSnapshot(await updateVideoClip(clipId, { ...propsOf(clip), ...patch }));
      setStatus(t("transport.video.clipUpdated"));
    });
  };

  const setFades = (clipId: string, fadeInSeconds: number, fadeOutSeconds: number) =>
    patchClip(clipId, {
      fadeInSeconds: fadeInSeconds > 0 ? fadeInSeconds : null,
      fadeOutSeconds: fadeOutSeconds > 0 ? fadeOutSeconds : null,
    });
  const setFit = (clipId: string, fit: VideoFit | null) => patchClip(clipId, { fit });
  const setColor = (clipId: string, color: string | null) => patchClip(clipId, { color });

  const selectedIds = () => useVideoStore.getState().selectedVideoClipIds;

  /** Split the selected video clips at `seconds`. False when none is selected
   * (so the audio split still runs for audio selections). */
  const splitSelectedAt = async (seconds: number): Promise<boolean> => {
    const ids = selectedIds();
    if (!ids.length) return false;
    await runAction(async () => {
      applyPlaybackSnapshot(await splitVideoClips(ids, seconds));
      useVideoStore.getState().clearVideoSelection();
      setStatus(t("transport.video.clipSplit"));
    });
    return true;
  };

  const deleteClips = (ids: string[]) => {
    if (!ids.length) return;
    void runAction(async () => {
      applyPlaybackSnapshot(await deleteVideoClips(ids));
      useVideoStore.getState().clearVideoSelection();
      setStatus(t("transport.video.clipsDeleted", { count: ids.length }));
    });
  };

  const duplicateClips = (ids: string[]) => {
    if (!ids.length) return;
    void runAction(async () => {
      applyPlaybackSnapshot(await duplicateVideoClips(ids));
      setStatus(t("transport.video.clipsDuplicated"));
    });
  };

  /** Keyboard entry points: true when a video selection handled the key. */
  const deleteSelected = () => {
    const ids = selectedIds();
    deleteClips([...ids]);
    return ids.length > 0;
  };
  const duplicateSelected = () => {
    const ids = selectedIds();
    duplicateClips([...ids]);
    return ids.length > 0;
  };

  const addVideoTrack = (insertAfterTrackId: string | null = null) => {
    void runAction(async () => {
      applyPlaybackSnapshot(
        await createTrack({
          name: t("transport.video.trackDefaultName"),
          kind: "video",
          insertAfterTrackId,
        }),
      );
      setStatus(t("transport.video.trackAdded"));
    });
  };

  return {
    importVideoPaths,
    addVideosFromDevice,
    finishDeviceImport,
    placeLibraryAssets,
    deleteLibraryAssets,
    moveClip,
    trimClip,
    setFades,
    setFit,
    setColor,
    splitSelectedAt,
    deleteClips,
    duplicateClips,
    deleteSelected,
    duplicateSelected,
    addVideoTrack,
    extractAudio,
    clipHasAudio,
  };
}

export type VideoClipHandlers = ReturnType<typeof createVideoClipHandlers>;
