import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  openDemoSession,
  deleteSessionAt,
  isAndroidApp,
  isMobileApp,
  listDefaultSessions,
  listSessionTemplates,
  listenToStorageVolumesChanged,
  pickSessionFolder,
  type DefaultSessionSummary,
  type SessionTemplateSummary,
} from "../desktopApi";
import {
  LANDING_RECENT_SESSIONS_LIMIT,
  loadRecentSessions,
  removeRecentSession,
  type RecentSessionEntry,
} from "../recentSessions";
import { useTemplateCatalogStore } from "../templates/templateCatalogStore";
import { formatUserFacingError } from "../errors/formatTransportError";
import { CloudLandingButton } from "../cloud";
import { alertDialog, confirmDialog } from "../../../shared/dialog/dialogService";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";

type MobileLandingProps = {
  /** Create the session under `parentDir` (a folder the user picked) — the
   * caller places it in the default folder when `parentDir` is omitted. */
  onCreateSession: (name: string, parentDir?: string) => void;
  /** Create a named session using a template from the app-local catalog. */
  onCreateSessionFromTemplate: (
    templatePath: string,
    name: string,
    parentDir?: string,
  ) => void;
  /** Browse for a .ltsession anywhere on the device via the system picker
   * (which remembers the app's last folder) — the desktop "Open" flow. */
  onOpenSessionFromPicker?: () => void;
  /** Reopen a session whose real filesystem path was persisted in the MRU. */
  onOpenSessionFromPath?: (path: string) => void;
  /** Import a whole `.ltset` as a new session via the system file picker.
   * Optional so the embedded "Sesiones…" modal can omit it. */
  onImportSession?: () => void;
  /** Import a Reaper/Ableton project (iOS: its folder) as a new session. */
  onImportExternalProject?: () => void;
  /** Render just the card (no full-stage backdrop) — used inside the
   * "Sesiones…" modal reachable from the FILE menu once a session is open. */
  embedded?: boolean;
};

/**
 * Landing screen for mobile, where native file dialogs are limited: sessions
 * are created by name and the user picks where to save them. Opening also uses
 * the system picker, which can reach device or cloud-provider locations. We
 * deliberately do NOT list the app's
 * default songs folder here — sessions live scattered across the device, so a
 * partial list keyed to one folder is misleading. Replaces the desktop
 * empty-state card, whose flows all go through `rfd` dialogs.
 */
export function MobileLanding({
  onCreateSession,
  onCreateSessionFromTemplate,
  onOpenSessionFromPicker,
  onOpenSessionFromPath,
  onImportSession,
  onImportExternalProject,
  embedded = false,
}: MobileLandingProps) {
  const { t } = useTranslation();
  const [sessionName, setSessionName] = useState("");
  const [creationTemplate, setCreationTemplate] = useState<
    SessionTemplateSummary | null | undefined
  >(undefined);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [isPickingFolder, setIsPickingFolder] = useState(false);
  const [templates, setTemplates] = useState<SessionTemplateSummary[]>([]);
  const [templatesLoading, setTemplatesLoading] = useState(true);
  const templateCatalogVersion = useTemplateCatalogStore((state) => state.version);
  const [importingTemplate, setImportingTemplate] = useState(false);
  const [recentSessions, setRecentSessions] = useState<RecentSessionEntry[]>(
    () => loadRecentSessions(),
  );
  // Android only: the sessions actually on disk in the app's songs folder.
  // The MRU cannot be the index there: localStorage can be lost or reset
  // independently during WebView upgrades and recovery, and a session the
  // list forgets would otherwise be unreachable (there is no "open from
  // device" on Android any more). Everywhere else the MRU is the right answer:
  // sessions are scattered across the device and only it knows where.
  const [deviceSessions, setDeviceSessions] = useState<DefaultSessionSummary[]>(
    [],
  );
  // Failure of a delete (the session is open, the folder is gone). Kept apart
  // from `folderError`, which belongs to the create form.
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [sessionNotice, setSessionNotice] = useState<string | null>(null);
  const [creatingDemo, setCreatingDemo] = useState(false);

  useEffect(() => {
    if (!isAndroidApp) {
      return;
    }
    let cancelled = false;
    const reload = () =>
      void listDefaultSessions()
        .then((sessions) => {
          if (!cancelled) {
            setDeviceSessions(sessions);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setDeviceSessions([]);
          }
        });
    reload();
    // Una microSD o un pendrive que entra o sale con esta pantalla abierta:
    // sus sesiones aparecen o se van sin tener que salir y volver.
    let unlisten: (() => void) | null = null;
    void listenToStorageVolumesChanged(reload).then((dispose) => {
      if (cancelled) {
        dispose();
      } else {
        unlisten = dispose;
      }
    }, () => {
      // Sin eventos (fuera de Tauri): la lista se queda como estaba, que es
      // lo que habia antes de este aviso.
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // The demo exists so a first run — and an App Store review — has something
  // to press. It is a normal session once created, so it opens through the
  // same prop the listed sessions use, and pressing again opens the same one
  // instead of leaving a trail of copies.
  const handleOpenDemoSession = async () => {
    setSessionError(null);
    setCreatingDemo(true);
    try {
      // Se abre por el mismo camino que cualquier otra sesion. Que no acabe
      // en "recientes" no lo decide este boton: lo decide
      // `rememberRecentSession`, que reconoce la demo venga de donde venga.
      onOpenSessionFromPath?.(await openDemoSession());
    } catch (error: unknown) {
      setSessionError(
        typeof error === "string"
          ? error
          : ((error as Error)?.message ??
              t("transport.shell.demoSongFailed")),
      );
    } finally {
      setCreatingDemo(false);
    }
  };

  /**
   * Delete a session from the device, after confirming. Android only: on iOS
   * and desktop the trash icon in the recents list means "forget this entry",
   * and the user has a file manager (Files) for the rest.
   *
   * El backend da por buena una sesion que ya no esta (no hay nada que
   * borrar), asi que la entrada de recientes se va tambien en ese caso: es lo
   * unico que quedaba de ella, y en iOS la lista se llena de rutas muertas
   * sola —el contenedor de la app cambia al reinstalar—.
   */
  const deleteSession = async (path: string, name: string) => {
    setSessionError(null);
    const confirmed = await confirmDialog(
      t("transport.shell.confirmDeleteSession", { name }),
    );
    if (!confirmed) {
      return;
    }
    setSessionNotice(null);
    let deleted: boolean;
    try {
      deleted = await deleteSessionAt(path);
    } catch (error: unknown) {
      setSessionError(
        typeof error === "string"
          ? error
          : ((error as Error)?.message ??
              t("transport.shell.deleteSessionFailed")),
      );
      return;
    }
    setRecentSessions(removeRecentSession(path));
    if (!deleted) {
      // Nothing on the device under that path: say what really happened
      // instead of letting the confirmation's "will be deleted" stand.
      setSessionNotice(t("transport.shell.sessionAlreadyGone", { name }));
    }
    if (isAndroidApp) {
      setDeviceSessions(await listDefaultSessions().catch(() => []));
    }
  };

  useEffect(() => {
    let cancelled = false;
    void listSessionTemplates()
      .then((nextTemplates) => {
        if (!cancelled) {
          setTemplates(nextTemplates);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setTemplates([]);
        }
      })
      .finally(() => {
        if (!cancelled) {
          setTemplatesLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [templateCatalogVersion]);

  const trimmedName = sessionName.trim();

  const submitCreate = () => {
    if (!trimmedName || isPickingFolder) {
      return;
    }
    const name = trimmedName;
    // Android has no "where to save" step: Google Play only grants the
    // all-files permission to file managers and the like, so sessions always
    // live in the app's own folder (see AndroidManifest.xml). iOS keeps the
    // picker — its security-scoped bookmarks hand back a real path the engine
    // can stream from, so a session there can live wherever the user wants.
    if (isAndroidApp) {
      setFolderError(null);
      setCreationTemplate(undefined);
      setSessionName("");
      if (creationTemplate) {
        onCreateSessionFromTemplate(creationTemplate.path, name);
      } else {
        onCreateSession(name);
      }
      return;
    }
    // Ask where to save first; cancelling the folder cancels the whole create
    // (no silent fallback to the app's private folder). Only after we have a
    // destination do we close the form and hand off to the backend.
    setFolderError(null);
    setIsPickingFolder(true);
    void pickSessionFolder(name)
      .then((parentDir) => {
        if (!parentDir) {
          // User cancelled the folder picker — leave the form as-is.
          return;
        }
        setCreationTemplate(undefined);
        setSessionName("");
        if (creationTemplate) {
          onCreateSessionFromTemplate(creationTemplate.path, name, parentDir);
        } else {
          onCreateSession(name, parentDir);
        }
      })
      .catch((error: unknown) => {
        setFolderError(
          typeof error === "string"
            ? error
            : ((error as Error)?.message ?? null),
        );
      })
      .finally(() => {
        setIsPickingFolder(false);
      });
  };

  return (
    <div className={embedded ? undefined : "lt-empty-state"}>
      <div className="lt-empty-state-card">
        <span className="lt-empty-state-eyebrow">
          {t("transport.shell.emptyEyebrow")}
        </span>
        <h1>{t("transport.shell.emptyTitle")}</h1>
        <p>{t("transport.shell.mobileEmptyDescription")}</p>

        {creationTemplate !== undefined ? (
          <form
            className="lt-mobile-landing-create"
            onSubmit={(event) => {
              event.preventDefault();
              submitCreate();
            }}
          >
            <input
              type="text"
              autoFocus
              value={sessionName}
              onChange={(event) => setSessionName(event.target.value)}
              placeholder={t("transport.shell.mobileSessionNamePlaceholder")}
              aria-label={t("transport.shell.mobileSessionNamePlaceholder")}
            />
            {folderError ? (
              <p className="lt-mobile-landing-name-taken" role="alert">
                {folderError}
              </p>
            ) : null}
            <div className="lt-empty-state-actions">
              <button
                type="submit"
                className="is-primary"
                disabled={!trimmedName || isPickingFolder}
              >
                {t("common.create")}
              </button>
              <button
                type="button"
                disabled={isPickingFolder}
                onClick={() => {
                  setCreationTemplate(undefined);
                  setSessionName("");
                  setFolderError(null);
                }}
              >
                {t("common.cancel")}
              </button>
            </div>
          </form>
        ) : (
          <div className="lt-empty-state-actions">
            <button
              type="button"
              className="is-primary"
              data-lt-tour={TOUR_TARGETS.landingCreate}
              onClick={() => setCreationTemplate(null)}
            >
              {t("common.create")}
            </button>
            {onOpenSessionFromPicker && !isAndroidApp ? (
              <button type="button" data-lt-tour={TOUR_TARGETS.landingOpen} onClick={onOpenSessionFromPicker}>
                {t("common.open")}
              </button>
            ) : null}
            {onImportSession ? (
              <button type="button" data-lt-tour={TOUR_TARGETS.landingImport} onClick={onImportSession}>
                {t("transport.shell.importSession", {
                  defaultValue: "Importar sesión",
                })}
              </button>
            ) : null}
            {onImportExternalProject ? (
              <button
                type="button"
                data-lt-tour={TOUR_TARGETS.landingImportExternal}
                onClick={onImportExternalProject}
              >
                {t("timelineTopbar.importExternalProject")}
              </button>
            ) : null}
            {/* Antes quedaba fuera porque el login de nube no existia en movil.
                Ya existe (deep link), y aqui es donde mas falta hace: bajarte
                una sesion del escritorio es lo primero que haces en el telefono. */}
            <CloudLandingButton />
          </div>
        )}

        <div className="lt-empty-state-columns" data-lt-tour={TOUR_TARGETS.landingCatalog}>
          <div className="lt-empty-state-templates">
            <div className="lt-empty-state-templates-header">
              <span>{t("transport.shell.templatesHeading")}</span>
              <button
                type="button"
                className="lt-link-button"
                disabled={importingTemplate}
                onClick={() => {
                  setImportingTemplate(true);
                  // Loaded on demand: the cloud flows bring the app's i18n with
                  // them, and the landing renders in tests that mock it.
                  void import("../templates/templateTransfer")
                    .then(({ importTemplateWithChoice }) => importTemplateWithChoice())
                    .catch((error: unknown) => {
                      void alertDialog(formatUserFacingError(error, t));
                    })
                    .finally(() => setImportingTemplate(false));
                }}
              >
                {t("songTemplates.importTemplate")}
              </button>
            </div>
            {templates.length > 0 ? (
              <ul className="lt-empty-state-template-list">
                {templates.map((template) => (
                  <li key={template.path}>
                    <button
                      type="button"
                      title={template.path}
                      onClick={() => {
                        setSessionName(template.name);
                        setFolderError(null);
                        setCreationTemplate(template);
                      }}
                    >
                      {template.name}
                    </button>
                  </li>
                ))}
              </ul>
            ) : templatesLoading ? (
              <p className="lt-empty-state-templates-empty">
                {t("transport.shell.templatesLoading")}
              </p>
            ) : (
              <p className="lt-empty-state-templates-empty">
                {t("transport.shell.noTemplates")}
              </p>
            )}
          </div>

          <div className="lt-empty-state-templates lt-empty-state-recents">
            <div className="lt-empty-state-templates-header">
              <span>
                {isAndroidApp
                  ? t("transport.shell.mobileSessionsHeading")
                  : t("transport.shell.recentsHeading")}
              </span>
            </div>
            {isMobileApp ? (
              <button
                type="button"
                className="lt-empty-state-demo-song"
                data-lt-tour={TOUR_TARGETS.landingDemoSong}
                disabled={creatingDemo}
                title={t("transport.shell.demoSongHint")}
                onClick={() => {
                  void handleOpenDemoSession();
                }}
              >
                <span className="material-symbols-outlined">graphic_eq</span>
                <span>{t("transport.shell.demoSong")}</span>
              </button>
            ) : null}
            {isAndroidApp ? (
              deviceSessions.length > 0 ? (
                <ul className="lt-empty-state-template-list">
                  {deviceSessions.map((entry) => (
                    <li
                      key={entry.songFile}
                      className="lt-empty-state-recent-row"
                    >
                      <button
                        type="button"
                        className="lt-empty-state-recent-open"
                        title={entry.songFile}
                        onClick={() => onOpenSessionFromPath?.(entry.songFile)}
                      >
                        {entry.name}
                      </button>
                      <button
                        type="button"
                        className="lt-empty-state-recent-remove"
                        title={t("transport.shell.deleteSession")}
                        aria-label={t("transport.shell.deleteSession")}
                        onClick={() => {
                          void deleteSession(entry.songFile, entry.name);
                        }}
                      >
                        <span className="material-symbols-outlined">
                          delete
                        </span>
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="lt-empty-state-templates-empty">
                  {t("transport.shell.mobileNoSessions")}
                </p>
              )
            ) : recentSessions.length > 0 ? (
              <ul className="lt-empty-state-template-list">
                {recentSessions
                  .slice(0, LANDING_RECENT_SESSIONS_LIMIT)
                  .map((entry) => (
                    <li key={entry.path} className="lt-empty-state-recent-row">
                      <button
                        type="button"
                        className="lt-empty-state-recent-open"
                        title={entry.path}
                        onClick={() => onOpenSessionFromPath?.(entry.path)}
                      >
                        {entry.name}
                      </button>
                      {/* On Android the trash DELETES the session: sessions
                          live in the app's own folders, out of reach of any
                          file manager. On iOS (Files) and desktop it only
                          forgets the entry; deleting is the user's, there. */}
                      <button
                        type="button"
                        className="lt-empty-state-recent-remove"
                        title={
                          isAndroidApp
                            ? t("transport.shell.deleteSession")
                            : t("transport.shell.removeRecent")
                        }
                        aria-label={
                          isAndroidApp
                            ? t("transport.shell.deleteSession")
                            : t("transport.shell.removeRecent")
                        }
                        onClick={() => {
                          if (isAndroidApp) {
                            void deleteSession(entry.path, entry.name);
                            return;
                          }
                          setRecentSessions(removeRecentSession(entry.path));
                        }}
                      >
                        <span className="material-symbols-outlined">
                          delete
                        </span>
                      </button>
                    </li>
                  ))}
              </ul>
            ) : (
              <p className="lt-empty-state-templates-empty">
                {t("transport.shell.noRecents")}
              </p>
            )}
            {sessionError ? (
              <p className="lt-mobile-landing-error" role="alert">
                {sessionError}
              </p>
            ) : null}
            {sessionNotice ? (
              <p className="lt-mobile-landing-notice" role="status">
                {sessionNotice}
              </p>
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
