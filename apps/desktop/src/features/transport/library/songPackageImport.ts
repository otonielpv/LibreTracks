import type { TransportSnapshot } from "@libretracks/shared/models";

import {
  createSongNamed,
  importExternalProjectFromPathWithProgress,
  importSongPackageFromPathWithProgress,
  isAndroidApp,
  pickAndImportSong,
  pickExternalProjectPath,
  pickSessionFolder,
} from "../desktopApi";
import { alertDialog } from "../../../shared/dialog/dialogService";
import { formatClock } from "../helpers";
import { rememberRecentSession } from "../recentSessions";
import { getSong } from "../songStore";
import type { LibraryDragDropDeps } from "./libraryDragDrop";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

type SongPackageImportDeps = Pick<
  LibraryDragDropDeps,
  | "t"
  | "setPackageUnpackUiState"
  | "applyPlaybackSnapshot"
  | "refreshLibraryState"
  | "mergeLibraryAssets"
  | "refreshSongView"
  | "setStatus"
  | "formatErrorStatus"
>;

/** "…/Mi Proyecto/Mi Cancion.als" → "Mi Cancion". */
export function externalProjectName(projectPath: string): string {
  const fileName = projectPath.split(/[\\/]/).pop() ?? "";
  const stem = fileName.replace(/\.[^.]*$/, "").trim();
  return stem || "Proyecto importado";
}

function currentRegionIds(): Set<string> {
  return new Set(getSong()?.regions.map((region) => region.id) ?? []);
}

/**
 * Where an import actually landed: the earliest region the refreshed song has
 * that it did not have before. The backend moves a song that does not fit at
 * the requested spot to the end of the setlist, so the requested position is
 * only the fallback (nothing new found, or the song view did not refresh).
 */
export function landedAtSeconds(regionIdsBefore: Set<string>, requestedSeconds: number): number {
  const added = (getSong()?.regions ?? []).filter((region) => !regionIdsBefore.has(region.id));
  if (added.length === 0) return requestedSeconds;
  return Math.min(...added.map((region) => region.startSeconds));
}

/**
 * Non-blocking song imports (`.ltpkg` and Reaper/Ableton projects) with the
 * "Descomprimiendo paquete…" indicator, library refresh and status line.
 * Split out of `libraryDragDrop.ts`: it only needs these deps, none of the
 * drag state.
 */
export function createSongPackageImport(getDeps: () => SongPackageImportDeps) {
  const deps = getDeps;

  // The unzip is over once the call resolves; what is left (library and song
  // view refresh) can still wait on the session. «Descomprimiendo» there
  // would be untrue.
  const finishingImportState = () => ({
    active: true,
    percent: 100,
    message: deps().t("transport.shell.importingProject", {
      defaultValue: "Importing project...",
    }),
  });

  function handleDroppedSongPackagePath(
    packagePath: string,
    dropSeconds: number,
  ) {
    return runSongPackageImportFlow(
      () => importSongPackageFromPathWithProgress(packagePath, dropSeconds),
      dropSeconds,
    );
  }

  // Same flow with the backend's native picker. Mobile goes through here: the
  // WebView dialog hands back a `content://` URI on Android, which the
  // path-based command cannot open ("No such file or directory").
  function pickAndImportSongPackageAt(dropSeconds: number) {
    return runSongPackageImportFlow(
      () => pickAndImportSong(dropSeconds),
      dropSeconds,
    );
  }

  async function runSongPackageImportFlow(
    load: () => Promise<TransportSnapshot | null>,
    dropSeconds: number,
  ) {
    // Non-blocking .ltpkg import for every path-based entry point (compact view
    // picker, compact OS drag, timeline drop from the file explorer). The
    // backend returns as soon as the package is unzipped + the structure is
    // persisted — it no longer waits for source decode — so we do NOT raise the
    // blocking shell overlay. The new tracks appear immediately, waveforms fill
    // in as sources decode, and play is progressive (decoded head audible, rest
    // silent). The user keeps full use of the UI throughout, like the audio
    // import. (Previously this sat behind the busy overlay until every source
    // finished decoding.)
    // Show the non-modal "Descomprimiendo paquete…" indicator for the duration
    // (the percent is fed by the load-progress listener). Cleared in `finally`
    // whether the import succeeds, is cancelled, or throws.
    deps().setPackageUnpackUiState({ active: true, percent: 0 });
    const regionIdsBefore = currentRegionIds();
    try {
      const snapshot = await load();
      if (!snapshot) {
        return;
      }
      // The backend only emits up to ~50% (decompress + merge); decode of the
      // sources is async and handed off to the "Preparing audio…" indicator. So
      // when the import call resolves the unpack phase is done — show 100% so it
      // doesn't visibly vanish at 40%. The refreshes below give it a frame to
      // paint before `finally` clears it.
      deps().setPackageUnpackUiState(finishingImportState());
      deps().applyPlaybackSnapshot(snapshot);
      const refreshedAssets = await deps().refreshLibraryState();
      deps().mergeLibraryAssets(refreshedAssets);
      await deps().refreshSongView();
      deps().setStatus(
        deps().t("transport.status.packageImportedAt", {
          time: formatClock(landedAtSeconds(regionIdsBefore, dropSeconds)),
        }),
      );
    } catch (error) {
      void recordFlowFailure("song_add", error);
      deps().setStatus(deps().formatErrorStatus(error));
    } finally {
      deps().setPackageUnpackUiState({ active: false, percent: 0 });
    }
  }

  // A Reaper/Ableton project dropped on the timeline from the OS file explorer.
  // Mirrors handleDroppedSongPackagePath (non-blocking, progress in the status
  // bar). The backend lands it at dropSeconds unless that overlaps an existing
  // song, in which case it appends after the setlist.
  async function handleDroppedExternalProjectPath(
    projectPath: string,
    dropSeconds: number,
  ) {
    try {
      await importExternalProjectAt(projectPath, dropSeconds);
    } catch (error) {
      void recordFlowFailure("external_project_import", error);
      deps().setStatus(deps().formatErrorStatus(error));
    }
  }

  async function importExternalProjectAt(
    projectPath: string,
    dropSeconds: number,
  ) {
    deps().setPackageUnpackUiState({ active: true, percent: 0 });
    const regionIdsBefore = currentRegionIds();
    try {
      const snapshot = await importExternalProjectFromPathWithProgress(
        projectPath,
        dropSeconds,
      );
      if (!snapshot) {
        return;
      }
      deps().setPackageUnpackUiState(finishingImportState());
      deps().applyPlaybackSnapshot(snapshot);
      const refreshedAssets = await deps().refreshLibraryState();
      deps().mergeLibraryAssets(refreshedAssets);
      await deps().refreshSongView({ sync: true });
      deps().setStatus(
        deps().t("transport.status.externalProjectImportedAt", {
          time: formatClock(landedAtSeconds(regionIdsBefore, dropSeconds)),
          defaultValue: "Proyecto Reaper/Ableton importado en {{time}}.",
        }),
      );
    } finally {
      deps().setPackageUnpackUiState({ active: false, percent: 0 });
    }
  }

  // Mobile: the user picks the project FOLDER in the system picker, which hands
  // back the `.als`/`.rpp` in it (on Android a handle, not a real path), and from
  // there it is the same import as the timeline drop. Lands after the last song of the setlist.
  //
  // `asNewSession` (the landing, with nothing open): the project becomes its own
  // session, named after the file and saved where the user chooses (iOS) or in
  // the default folder (Android), as with "Create session". Otherwise it is appended to the open one.
  async function pickAndImportExternalProject(asNewSession = false) {
    try {
      const projectPath = await pickExternalProjectPath();
      if (!projectPath) {
        return;
      }
      if (!asNewSession) {
        await importExternalProjectAt(projectPath, getSong()?.durationSeconds ?? 0);
        return;
      }
      const name = externalProjectName(projectPath);
      // Android has no "where to save" step (Play does not grant the all-files
      // permission): sessions live in the app's own folder, as in "Create".
      // iOS asks, and cancelling the folder cancels the import.
      let parentDir: string | undefined;
      if (!isAndroidApp) {
        const picked = await pickSessionFolder(name);
        if (!picked) {
          return;
        }
        parentDir = picked;
      }
      const created = await createSongNamed(name, parentDir);
      if (!created) {
        return;
      }
      if (created.songFilePath) {
        await rememberRecentSession(created.songFilePath);
      }
      deps().applyPlaybackSnapshot(created);
      await importExternalProjectAt(projectPath, 0);
    } catch (error) {
      void recordFlowFailure("external_project_import", error);
      const message = deps().formatErrorStatus(error);
      deps().setStatus(message);
      // A phone shows no status line: without this, a folder with no project
      // in it looks like a button that does nothing.
      void alertDialog(message);
    }
  }

  return {
    handleDroppedSongPackagePath,
    pickAndImportSongPackageAt,
    handleDroppedExternalProjectPath,
    pickAndImportExternalProject,
  };
}
