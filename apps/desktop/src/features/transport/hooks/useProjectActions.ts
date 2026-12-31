import type { SessionExportMode } from "../panels/ExportSessionModal";
import type {
  LibraryAssetSummary,
  ProjectLoadProgressEvent,
  TransportSnapshot,
} from "@libretracks/shared/models";
import {
  createSong,
  createSongFromTemplateFile,
  createSongFromTemplateNamed,
  createSongFromTemplatePath,
  createSongNamed,
  exportSessionPackage,
  exportSessionPackageAt,
  getProjectLoadProgressSnapshot,
  importSessionPackage,
  importSongPackageFromPathWithProgress,
  isMobileApp,
  listenToSessionExportProgress,
  openProject,
  openProjectFromPath,
  pickAndImportExternalProject,
  pickAndImportExternalProjectIntoSession,
  pickAndImportSong,
  saveProject,
  saveProjectAs,
} from "../desktopApi";
import { nextPaint } from "../library/pendingAudioImports";
import { rememberRecentSession } from "../recentSessions";
import type { SidebarTab } from "../types";
import {
  recordProductEvent,
  type ProductEventName,
} from "../../telemetry/telemetry";
import { noteStoreReviewMoment } from "../../storeReview/storeReview";
import { useOpenWithFile } from "./useOpenWithFile";
import { isImportDestinationCancelled } from "../importDestinationCancelled";
import { templateDroppedRuleCount } from "../panels/mixScenes/sceneRules";
import { getSong } from "../songStore";
import { readStoredDefaultViewMode } from "../defaultViewMode";
import { DEFAULT_VIEW_MODE, useTimelineUIStore } from "../uiStore";
import type { PackageUnpackUiState } from "../library/packageUnpackProgress";
import { previewCueFiles } from "../cues/cueFiles";
import { observeCommand } from "../../telemetry/operationTelemetry";

type UseProjectActionsProps = {
  runAction: (
    work: () => Promise<void>,
    options?: { busy?: boolean },
  ) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setProjectViewHydrating: (hydrating: boolean) => void;
  setBusyFeedback: (feedback: {
    message: string;
    percent?: number;
    detail?: string;
  } | null) => void;
  registerProjectLoadProgressListener: () => Promise<() => void>;
  refreshSongView: (options?: { sync?: boolean }) => Promise<unknown>;
  refreshLibraryState: (options?: {
    preserveAssets?: LibraryAssetSummary[];
  }) => Promise<LibraryAssetSummary[]>;
  t: (key: string, options?: Record<string, unknown>) => string;
  setStatus: (status: string) => void;
  setActiveSidebarTab: (tab: SidebarTab | null) => void;
  setPackageUnpackUiState: (state: PackageUnpackUiState) => void;
  setSessionExportUiState: (
    state: { active: boolean; percent: number; message: string },
  ) => void;
  getImportPositionSeconds: () => number;
  beginProjectAudioPreparation: (startedAtUnixMs: number) => void;
  cancelProjectAudioPreparation: () => void;
  /**
   * Si hay una sesion cargada ahora mismo. Solo lo consulta el "abrir con" del
   * sistema, y como funcion porque su oyente vive todo el proceso: leerlo al
   * montar congelaria la respuesta al estado del arranque.
   */
  hasOpenSession: () => boolean;
};

export function useProjectActions({
  runAction,
  applyPlaybackSnapshot,
  setProjectViewHydrating,
  setBusyFeedback,
  registerProjectLoadProgressListener,
  refreshSongView,
  refreshLibraryState,
  t,
  setStatus,
  setActiveSidebarTab,
  setPackageUnpackUiState,
  setSessionExportUiState,
  getImportPositionSeconds,
  beginProjectAudioPreparation,
  cancelProjectAudioPreparation,
  hasOpenSession,
}: UseProjectActionsProps) {
  function applyProjectProgressFeedback(event: ProjectLoadProgressEvent) {
    const detail =
      event.sourcesTotal > 0
        ? `${event.sourcesReady}/${event.sourcesTotal} fuentes | RAM ${event.ramCacheMb} MB | disco ${event.diskCacheMb} MB`
        : undefined;
    setBusyFeedback({
      message: event.message,
      percent: event.percent,
      detail,
    });
  }

  function startProjectProgressPolling(startedAtUnixMs: number) {
    let stopped = false;
    let timeoutId: number | null = null;
    const poll = async () => {
      try {
        const event = await getProjectLoadProgressSnapshot();
        if (
          event &&
          (!event.emittedAtUnixMs || event.emittedAtUnixMs >= startedAtUnixMs)
        ) {
          applyProjectProgressFeedback(event);
        }
      } catch {
        // Best effort: progress events still update the overlay if polling fails.
      } finally {
        if (!stopped) {
          timeoutId = window.setTimeout(poll, 250);
        }
      }
    };
    timeoutId = window.setTimeout(poll, 0);
    return () => {
      stopped = true;
      if (timeoutId !== null) {
        window.clearTimeout(timeoutId);
      }
    };
  }

  function handleCreateSongClick() {
    void runAction(
      async () => {
        const nextSnapshot = await createSong();
        if (!nextSnapshot) {
          return;
        }

        if (nextSnapshot.songFilePath) {
          await rememberRecentSession(nextSnapshot.songFilePath);
        }
        applyPlaybackSnapshot(nextSnapshot);
        recordProductEvent("project_created");
        setActiveSidebarTab(null);
        setStatus(
          nextSnapshot.songFilePath
            ? t("transport.status.projectCreatedAt", {
                path: nextSnapshot.songFilePath,
              })
            : t("transport.status.projectCreated"),
        );
      },
      { busy: true },
    );
  }

  // Shared body for the two flows that REPLACE the loaded session: "Open
  // project" and "Import session (.ltset)". The blocking overlay lasts until
  // the model is ready; the persistent preparation indicator remains visible
  // until the backend emits the final audio-ready event.
  // `loadingMessage` lets the import flow say "Importando sesión…" instead.
  function runProjectLoadFlow(
    loader: () => Promise<TransportSnapshot | null>,
    loadingMessage: string,
    successEvent: Extract<ProductEventName, "project_created" | "project_opened">,
  ) {
    // Returned so a caller can tell when the loader is finished with its
    // source: the Drive import deletes the staged package at that point.
    return runAction(
      async () => {
        let unlistenProjectProgress: (() => void) | null = null;
        let stopProjectProgressPolling: (() => void) | null = null;
        const progressStartedAt = Date.now();
        beginProjectAudioPreparation(progressStartedAt);
        setProjectViewHydrating(true);
        setBusyFeedback({ message: loadingMessage, percent: 2 });
        try {
          unlistenProjectProgress = await registerProjectLoadProgressListener();
          stopProjectProgressPolling = startProjectProgressPolling(progressStartedAt);
          await nextPaint();
          // The loader returns null if the user cancels the native dialog. A
          // non-null result means the model can be shown, while audio may keep
          // preparing in the background under useProjectAudioPreparation.
          const nextSnapshot = await loader();
          if (!nextSnapshot) {
            cancelProjectAudioPreparation();
            setProjectViewHydrating(false);
            setBusyFeedback(null);
            return;
          }
          if (nextSnapshot.songFilePath) {
            await rememberRecentSession(nextSnapshot.songFilePath);
          }
          const nextSong = await refreshSongView({ sync: true });
          applyPlaybackSnapshot(nextSnapshot);
          recordProductEvent(successEvent);
          if (successEvent === "project_opened") {
            // Read on every open, not once at app start: the user may change
            // the preference in Settings right before opening a session.
            useTimelineUIStore
              .getState()
              .setViewMode(readStoredDefaultViewMode(DEFAULT_VIEW_MODE));
          }
          setActiveSidebarTab(null);
          setBusyFeedback({
            message: t("transport.shell.projectReady", {
              defaultValue: "Proyecto listo para reproducir.",
            }),
            percent: 100,
          });
          // Wait two animation frames so React commits the new SongView and
          // paints the tracks before we tear down the loading overlay;
          // prevents the 1-2s flash of an empty timeline between the
          // overlay closing and the tracks appearing.
          await nextPaint();
          setProjectViewHydrating(false);
          if (successEvent === "project_opened") {
            void noteStoreReviewMoment("sessionOpened");
          }
        } catch (error) {
          cancelProjectAudioPreparation();
          if (successEvent === "project_opened") {
            recordProductEvent("project_open_failed");
          }
          setProjectViewHydrating(false);
          setBusyFeedback(null);
          throw error;
        } finally {
          stopProjectProgressPolling?.();
          unlistenProjectProgress?.();
        }
      },
      { busy: true },
    );
  }

  function handleOpenProjectClick() {
    runProjectLoadFlow(
      openProject,
      t("transport.shell.loadingProject", {
        defaultValue: "Opening project...",
      }),
      "project_opened",
    );
  }

  // Mobile landing flow: sessions are named in-app, while the platform-specific
  // picker supplies the destination folder and a reopenable filesystem path.
  function handleCreateSongNamed(name: string, parentDir?: string) {
    void runAction(
      async () => {
        const nextSnapshot = await createSongNamed(name, parentDir);
        if (!nextSnapshot) {
          return;
        }

        if (nextSnapshot.songFilePath) {
          await rememberRecentSession(nextSnapshot.songFilePath);
        }
        applyPlaybackSnapshot(nextSnapshot);
        recordProductEvent("project_created");
        setActiveSidebarTab(null);
        setStatus(
          nextSnapshot.songFilePath
            ? t("transport.status.projectCreatedAt", {
                path: nextSnapshot.songFilePath,
              })
            : t("transport.status.projectCreated"),
        );
      },
      { busy: true },
    );
  }

  function handleOpenProjectFromPath(songFile: string) {
    runProjectLoadFlow(
      () => openProjectFromPath(songFile),
      t("transport.shell.loadingProject", {
        defaultValue: "Opening project...",
      }),
      "project_opened",
    );
  }

  // Import a whole session (.ltset) and open it as a NEW session, replacing the
  // current one — the "create at home, play live elsewhere" flow. Works from the
  // empty-state landing too (no session needs to be open first). The native
  // dialogs (pick .ltset, choose destination folder) run backend-side.
  /**
   * Import a `.ltset` as a new session.
   *
   * `sourcePath` skips the file picker only; the destination folder is still
   * chosen by the user. It is how a set fetched from the cloud reuses this exact
   * flow instead of growing a parallel one.
   */
  function handleImportSessionClick(sourcePath?: string) {
    return runProjectLoadFlow(
      async () => {
        try {
          return await importSessionPackage(sourcePath);
        } catch (error) {
          if (!isImportDestinationCancelled(error)) {
            throw error;
          }
          // The .ltset was chosen but the "save imported session as" dialog
          // was closed: say why nothing opened instead of failing silently.
          setStatus(
            t("transport.status.importSessionNeedsDestination", {
              defaultValue:
                "Importación cancelada. Tras elegir el archivo .ltset, elige dónde guardar la sesión importada.",
            }),
          );
          return null;
        }
      },
      t("transport.shell.importingSession", {
        defaultValue: "Importando sesión...",
      }),
      "project_opened",
    );
  }

  // Export the whole session as a portable .ltset. The mode (full/light) is
  // chosen in the ExportSessionModal before this runs; the native save dialog
  // opens backend-side. The export runs on a worker thread and streams progress
  // via the session:export-progress event into a non-modal indicator, so a large
  // full export shows real percent (and the user keeps using the UI). We resolve
  // on the terminal `done` event.
  /**
   * Export the session as a `.ltset`.
   *
   * `writePath` skips the save dialog and writes there instead, which is how the
   * cloud export produces a file to upload. The progress choreography is
   * identical either way, so the user sees the same indicator regardless of
   * where the set is going.
   */
  function handleExportSessionConfirm(
    mode: SessionExportMode,
    writePath?: string,
    includeVideo = false,
    suggestedName?: string,
  ) {
    const includeAudio = mode !== "light";
    const prepared = mode === "optimized";
    // Returned rather than discarded: the cloud export has to know WHEN the
    // .ltset exists on disk before it can upload it.
    return runAction(async () => {
      // Register the progress listener BEFORE invoking the command so we don't
      // miss early events. `finished` resolves on the terminal `done` event.
      let resolveFinished: (() => void) | null = null;
      let rejectFinished: ((error: Error) => void) | null = null;
      const finished = new Promise<void>((resolve, reject) => {
        resolveFinished = resolve;
        rejectFinished = reject;
      });
      const unlisten = await listenToSessionExportProgress((event) => {
        setSessionExportUiState({
          active: !event.done || Boolean(event.error),
          percent: event.percent,
          message: event.message,
        });
        if (event.done) {
          observeCommand(
            "start_export_session_package",
            writePath ? { writePath } : undefined,
            event.error ? { ok: false, error: event.error } : { ok: true, result: true },
          );
          if (event.error) {
            rejectFinished?.(new Error(event.error));
          } else {
            resolveFinished?.();
          }
        }
      });

      try {
        setSessionExportUiState({
          active: true,
          percent: 0,
          message: t("transport.shell.exportingSession", {
            defaultValue: "Exportando sesión...",
          }),
        });
        const started = writePath
          ? await exportSessionPackageAt(writePath, includeAudio, prepared, includeVideo)
          : await exportSessionPackage(includeAudio, prepared, includeVideo, suggestedName);
        if (!started) {
          // User cancelled the save dialog: no terminal event will arrive.
          setSessionExportUiState({ active: false, percent: 0, message: "" });
          return;
        }
        await finished;
        recordProductEvent("session_exported");
        setStatus(
          t("transport.status.sessionExported", {
            defaultValue: "Sesión exportada.",
          }),
        );
        // Briefly leave the 100% indicator up, then clear it.
        window.setTimeout(() => {
          setSessionExportUiState({ active: false, percent: 0, message: "" });
        }, 1200);
      } catch (error) {
        recordProductEvent("session_export_failed");
        setSessionExportUiState({ active: false, percent: 0, message: "" });
        throw error;
      } finally {
        unlisten();
      }
    });
  }

  /**
   * Import a `.ltpkg` into the current session.
   *
   * `sourcePath` skips the file picker and imports that package directly. It is
   * how the cloud flow reuses this exact path instead of growing a second
   * import that would drift from this one: a package fetched from Drive is
   * staged locally and arrives here as an ordinary path.
   */
  function handleImportSongClick(sourcePath?: string) {
    // Non-blocking import: the backend returns as soon as the package is
    // unzipped + the song structure is persisted (it no longer waits for every
    // source to finish decoding). So we do NOT raise the blocking shell overlay
    // (no `busy: true`, no setProjectViewHydrating) — the timeline shows the new
    // tracks immediately, waveforms fill in as they decode, and play is
    // progressive (decoded head audible, rest silent). The user can keep using
    // the UI throughout, exactly like the audio-file import.
    //
    // Returned for the same reason as `handleImportSessionClick`: it resolves
    // once the package has been unzipped and is no longer needed.
    return runAction(async () => {
      setStatus(
        t("transport.shell.importingProject", {
          defaultValue: "Importing project...",
        }),
      );
      // Non-modal "Descomprimiendo paquete…" indicator (percent fed by the
      // project:load-progress listener), so the user sees the import is working
      // even though we don't raise the blocking overlay. Cleared in `finally`.
      setPackageUnpackUiState({ active: true, percent: 0 });
      try {
        let nextSnapshot: TransportSnapshot | null;
        if (sourcePath) {
          nextSnapshot = await importSongPackageFromPathWithProgress(
            sourcePath,
            getImportPositionSeconds(),
          );
        } else {
          // Every platform now picks natively. Mobile used to detour through
          // the WebView chooser and stage the file in base64 slices over IPC,
          // because neither rfd (iOS) nor a path (Android content:// URIs)
          // was available — but the backend grew a native picker for both, and
          // the detour cost a full extra copy of the package at roughly 7 MB/s:
          // ~4.7 minutes of a frozen 0% for a 2 GB package on a low-end phone.
          // See docs/plans/completed/android-low-end/.
          nextSnapshot = await pickAndImportSong();
        }
        if (!nextSnapshot) {
          return;
        }
        // Backend emits up to ~50% (decompress + merge); source decode is async
        // and shown by the "Preparing audio…" indicator. The unpack phase is
        // done once the call resolves — show 100% so it doesn't vanish mid-bar.
        setPackageUnpackUiState({
          active: true,
          percent: 100,
          message: t("transport.shell.importingProject", {
            defaultValue: "Importing project...",
          }),
        });
        const nextSong = await refreshSongView({ sync: true });
        applyPlaybackSnapshot(nextSnapshot);
        await refreshLibraryState();
        setActiveSidebarTab(null);
        if (nextSong) {
          setStatus(t("transport.status.songImported"));
        }
      } finally {
        setPackageUnpackUiState({ active: false, percent: 0 });
      }
    });
  }

  function handleImportExternalProjectClick() {
    void runAction(
      async () => {
        let unlistenProjectProgress: (() => void) | null = null;
        setProjectViewHydrating(true);
        setBusyFeedback({
          message: t("transport.shell.importingProject", {
            defaultValue: "Importing project...",
          }),
          percent: 2,
        });
        try {
          unlistenProjectProgress = await registerProjectLoadProgressListener();
          const result = await pickAndImportExternalProjectIntoSession();
          if (!result) {
            setProjectViewHydrating(false);
            setBusyFeedback(null);
            return;
          }

          setBusyFeedback({
            message: t("transport.shell.loadingProjectView", {
              defaultValue: "Loading project view...",
            }),
            percent: 96,
          });

          const nextSong = await refreshSongView({ sync: true });
          if (result.snapshot.songFilePath) {
            await rememberRecentSession(result.snapshot.songFilePath);
          }
          applyPlaybackSnapshot(result.snapshot);
          await refreshLibraryState({ preserveAssets: result.libraryAssets ?? undefined });
          setActiveSidebarTab(null);
          setStatus(t("transport.status.externalProjectImported"));

          if (nextSong) {
            await nextPaint();
            setProjectViewHydrating(false);
          }
        } catch (error) {
          setProjectViewHydrating(false);
          setBusyFeedback(null);
          throw error;
        } finally {
          unlistenProjectProgress?.();
        }
      },
      { busy: true },
    );
  }

  function handleImportExternalProjectWizardClick() {
    void runAction(
      async () => {
        let unlistenProjectProgress: (() => void) | null = null;
        setProjectViewHydrating(true);
        setBusyFeedback({
          message: t("transport.shell.importingProject", {
            defaultValue: "Importing project...",
          }),
          percent: 2,
        });
        try {
          unlistenProjectProgress = await registerProjectLoadProgressListener();
          const result = await pickAndImportExternalProject();
          if (!result) {
            setProjectViewHydrating(false);
            setBusyFeedback(null);
            return;
          }

          setBusyFeedback({
            message: t("transport.shell.loadingProjectView", {
              defaultValue: "Loading project view...",
            }),
            percent: 96,
          });

          const nextSong = await refreshSongView({ sync: true });
          applyPlaybackSnapshot(result.snapshot);
          await refreshLibraryState({ preserveAssets: result.libraryAssets ?? undefined });
          setActiveSidebarTab(null);
          setStatus(
            result.snapshot.songFilePath
              ? t("transport.status.externalProjectImportedAndSavedAt", {
                  path: result.snapshot.songFilePath,
                })
              : t("transport.status.externalProjectImportedAndSaved"),
          );

          if (nextSong) {
            await nextPaint();
            setProjectViewHydrating(false);
          }
        } catch (error) {
          setProjectViewHydrating(false);
          setBusyFeedback(null);
          throw error;
        } finally {
          unlistenProjectProgress?.();
        }
      },
      { busy: true },
    );
  }

  function handleSaveProjectClick() {
    void runAction(
      async () => {
        const nextSnapshot = await saveProject();
        recordProductEvent("project_saved");
        void noteStoreReviewMoment("projectSaved");
        applyPlaybackSnapshot(nextSnapshot);
        setStatus(
          nextSnapshot.songFilePath
            ? t("transport.status.projectSavedAt", {
                path: nextSnapshot.songFilePath,
              })
            : t("transport.status.projectSaved"),
        );
      },
      { busy: true },
    );
  }

  function handleSaveProjectAsClick() {
    void runAction(
      async () => {
        const nextSnapshot = await saveProjectAs();
        if (!nextSnapshot) {
          return;
        }

        if (nextSnapshot.songFilePath) {
          await rememberRecentSession(nextSnapshot.songFilePath);
        }
        recordProductEvent("project_saved");
        applyPlaybackSnapshot(nextSnapshot);
        setStatus(
          nextSnapshot.songFilePath
            ? t("transport.status.projectSavedAt", {
                path: nextSnapshot.songFilePath,
              })
            : t("transport.status.projectSavedNewLocation"),
        );
      },
      { busy: true },
    );
  }

  // Save the current session's organizational structure (tracks, folders,
  // routing) as a reusable `.lttemplate`, on this device or in the cloud. No
  // session reload, so this does NOT go through runProjectLoadFlow.
  function handleSaveAsTemplateClick() {
    void runAction(
      async () => {
        // Loaded on demand, like the other template entry points: the
        // transport tree is timing-sensitive in tests, and the cloud flows
        // are only needed once someone saves a template.
        const { saveTemplateWithChoice } = await import("../templates/templateTransfer");
        const saved = await saveTemplateWithChoice(
          getSong()?.title ?? t("transport.cloud.kindTemplate"),
        );
        if (!saved) {
          return;
        }
        // Scenes travel with the template, minus the rules by track id
        // (plan live-scenes, paso 07): say how many stayed behind.
        const droppedRules = templateDroppedRuleCount(getSong()?.mixScenes);
        setStatus(
          droppedRules > 0
            ? t("transport.status.templateSavedDroppedRules", { count: droppedRules })
            : t("transport.status.templateSaved", {
                defaultValue: "Plantilla guardada.",
              }),
        );
      },
      // Not busy: the first step is the «este equipo o la nube» question, and
      // the busy overlay would cover it. Writing a template is kilobytes, and
      // the upload has its own progress toast.
    );
  }

  // Create a new session from a template (either one listed on the landing,
  // known by `templatePath`, or one picked via an open dialog when omitted).
  // Reuses the same hydrate-with-progress flow as opening a project.
  function handleCreateSongFromTemplate(templatePath?: string) {
    runProjectLoadFlow(
      () =>
        templatePath
          ? createSongFromTemplatePath(templatePath)
          : createSongFromTemplateFile(),
      t("transport.shell.creatingFromTemplate", {
        defaultValue: "Creando sesión desde plantilla...",
      }),
      "project_created",
    );
  }

  function handleCreateSongFromTemplateNamed(
    templatePath: string,
    name: string,
    parentDir?: string,
  ) {
    runProjectLoadFlow(
      () => createSongFromTemplateNamed(templatePath, name, parentDir),
      t("transport.shell.creatingFromTemplate", {
        defaultValue: "Creando sesión desde plantilla...",
      }),
      "project_created",
    );
  }

  // Doble click en un .ltsession / .ltset / .ltpkg / .lttemplate del
  // explorador. No estrena ningun flujo: reparte entre los cuatro de aqui
  // arriba (ver ../openWithFile.ts). Se cablea en este hook y no en el panel
  // porque es donde ya viven los cuatro manejadores, `t` y `setStatus`.
  useOpenWithFile({
    hasOpenSession,
    openSession: handleOpenProjectFromPath,
    importSet: handleImportSessionClick,
    createFromTemplate: handleCreateSongFromTemplate,
    importSongPackage: handleImportSongClick,
    importCues: (path) => void previewCueFiles([path]),
    warnSongPackageNeedsSession: (name) =>
      setStatus(
        t("transport.status.openWithNeedsSession", {
          name,
          defaultValue: `Abre o crea una sesion y despues importa "${name}" en ella.`,
        }),
      ),
  });

  return {
    handleCreateSongClick,
    handleCreateSongNamed,
    handleOpenProjectClick,
    handleOpenProjectFromPath,
    handleImportSongClick,
    handleImportSessionClick,
    handleExportSessionConfirm,
    handleImportExternalProjectClick,
    handleImportExternalProjectWizardClick,
    handleSaveProjectClick,
    handleSaveProjectAsClick,
    handleSaveAsTemplateClick,
    handleCreateSongFromTemplate,
    handleCreateSongFromTemplateNamed,
  };
}
