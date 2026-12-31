import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import type {
  FolderRelinkResult,
  MissingMediaEntry,
} from "@libretracks/shared/desktopApi";
import { getMissingMedia, isAndroidApp } from "@libretracks/shared/desktopApi";

import { DismissibleError } from "../../../shared/DismissibleError";
import { confirmDialog } from "../../../shared/dialog/dialogService";
import { formatUserFacingError } from "../errors/formatTransportError";
import { useDismissOnBack } from "../mobile/backNavigation";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

type Props = {
  onClose: () => void;
  /**
   * Volver a enlazar `filePath` con `replacementPath`. Lo implementa el
   * llamante porque el camino difiere por plataforma (diálogo nativo en
   * escritorio, selector del WebView + import por etapas en Android) y ese
   * conocimiento ya vive allí.
   */
  onRelink: (filePath: string, replacementPath: string) => Promise<void>;
  /** Buscar a mano: abre el selector de ficheros del sistema. */
  onLocate: (filePath: string) => Promise<void> | void;
  /** Quitar de la sesión el fichero y los clips que lo usan (deshacible). */
  onRemove: (filePath: string) => Promise<void>;
  /**
   * Elegir una carpeta y volver a enlazar de golpe todo lo que falta y esté
   * dentro, en sus subcarpetas también; con `songId`, solo lo de esa canción
   * (su carpeta desempata los nombres repetidos). `null` = cancelado.
   */
  onRelinkFromFolder?: (
    songId: string | null,
  ) => Promise<FolderRelinkResult | null>;
  /** Pregunta antes de quitar; por defecto el diálogo de la app. */
  confirm?: (message: string) => Promise<boolean>;
};

/**
 * Los ficheros que faltan, en una pantalla, al estilo del gestor de Ableton.
 *
 * Existe porque LibreTracks **referencia** el audio original en vez de
 * copiarlo, y referenciar tiene un coste conocido: el usuario mueve, renombra
 * o borra el original y se entera en mitad de un directo. Aquí ve de un
 * vistazo qué falta, **qué pistas se van a quedar mudas** y dónde se esperaba
 * cada fichero.
 *
 * Los candidatos se **proponen**: un fichero con el mismo nombre no es
 * necesariamente el mismo fichero, y enlazar el equivocado en silencio es peor
 * que no encontrarlo. Cada propuesta lleva su botón.
 *
 * No es un diálogo bloqueante al abrir la sesión, a propósito: la sesión se
 * abre igual y suena lo que pueda sonar. Esto se abre cuando el usuario pulsa
 * el aviso.
 */
export function MissingMediaModal({
  onClose,
  onRelink,
  onLocate,
  onRemove,
  onRelinkFromFolder,
  confirm = confirmDialog,
}: Props) {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<MissingMediaEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busyPath, setBusyPath] = useState<string | null>(null);
  const [folderSummary, setFolderSummary] = useState<string | null>(null);

  useDismissOnBack(onClose);

  const refresh = useCallback(async () => {
    try {
      setEntries(await getMissingMedia());
    } catch (err) {
      void recordFlowFailure("missing_media", err);
      setError(formatUserFacingError(err, t));
      setEntries([]);
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const describeFolderResult = (result: FolderRelinkResult) => {
    const parts = [
      t("transport.missingMedia.folderRelinked", {
        defaultValue: "Enlazados {{count}} de {{total}}.",
        count: result.relinked,
        total: result.missingBefore,
      }),
    ];
    if (result.ambiguous > 0) {
      parts.push(
        t("transport.missingMedia.folderAmbiguous", {
          defaultValue:
            "{{count}} tienen varios archivos posibles: elígelos abajo.",
          count: result.ambiguous,
        }),
      );
    }
    return parts.join(" ");
  };

  const canSearchFolder = Boolean(onRelinkFromFolder) && !isAndroidApp;
  const noSongLabel = t("transport.missingMedia.noSong", {
    defaultValue: "Fuera de las canciones",
  });

  const renderEntry = (entry: MissingMediaEntry) => (
    <li key={entry.filePath} className="lt-missing-media-item">
      <div className="lt-missing-media-name">
        <span
          className="material-symbols-outlined"
          aria-hidden="true"
        >
          warning
        </span>
        {entry.fileName}
      </div>
      <div className="lt-missing-media-tracks">
        {t("transport.missingMedia.usedBy", {
          defaultValue: "Lo usan: {{tracks}}",
          tracks: entry.trackNames.join(", "),
        })}
      </div>
      {entry.songs?.length > 1 ? (
        <div className="lt-missing-media-tracks">
          {t("transport.missingMedia.alsoIn", {
            defaultValue: "También en: {{songs}}",
            songs: entry.songs
              .slice(1)
              .map((song) => song.name)
              .join(", "),
          })}
        </div>
      ) : null}
      <code
        className="lt-missing-media-path"
        title={entry.expectedPath}
      >
        {entry.expectedPath}
      </code>

      <div className="lt-missing-media-actions">
        {entry.candidates.map((candidate) => (
          <button
            key={candidate}
            type="button"
            className="lt-dialog-button lt-dialog-button--primary"
            disabled={busyPath !== null}
            title={candidate}
            onClick={() =>
              void run(entry.filePath, () =>
                onRelink(entry.filePath, candidate),
              )
            }
          >
            {t("transport.missingMedia.useCandidate", {
              defaultValue: "Usar el de {{folder}}",
              folder: parentFolderName(candidate),
            })}
          </button>
        ))}
        <button
          type="button"
          className={`lt-dialog-button${entry.candidates.length ? "" : " lt-dialog-button--primary"}`}
          disabled={busyPath !== null}
          onClick={() =>
            void run(entry.filePath, () => onLocate(entry.filePath))
          }
        >
          {t("transport.missingMedia.locate", {
            defaultValue: "Buscar…",
          })}
        </button>
        <button
          type="button"
          className="lt-dialog-button lt-dialog-button--danger"
          disabled={busyPath !== null}
          onClick={() =>
            void run(entry.filePath, async () => {
              const sure = await confirm(
                t("transport.missingMedia.removeConfirm", {
                  defaultValue:
                    "¿Quitar {{name}} de la sesión? Se borran los clips que lo usan. Puedes deshacerlo.",
                  name: entry.fileName,
                  count: entry.clipCount,
                }),
              );
              if (sure) await onRemove(entry.filePath);
            })
          }
        >
          {t("transport.missingMedia.remove", {
            defaultValue: "Quitar de la sesión",
          })}
        </button>
      </div>
    </li>
  );

  const run = useCallback(
    async (filePath: string, action: () => Promise<void> | void) => {
      setBusyPath(filePath);
      setError(null);
      setFolderSummary(null);
      try {
        await action();
        await refresh();
      } catch (err) {
        void recordFlowFailure("missing_media", err);
        setError(formatUserFacingError(err, t));
      } finally {
        setBusyPath(null);
      }
    },
    [refresh, t],
  );

  return (
    <div className="lt-modal-backdrop" onClick={onClose}>
      <section
        className="lt-settings-modal lt-missing-media-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="lt-missing-media-title"
        onClick={(event) => event.stopPropagation()}
      >
        <header className="lt-settings-modal-header">
          <div>
            <h2 id="lt-missing-media-title">
              {t("transport.missingMedia.title", {
                defaultValue: "Archivos que faltan",
              })}
            </h2>
            <p>
              {t("transport.missingMedia.description", {
                defaultValue:
                  "La sesión apunta a estos audios y no están donde se esperaba. Las pistas que los usan suenan mudas hasta que los vuelvas a enlazar.",
              })}
            </p>
          </div>
          <button
            type="button"
            className="lt-settings-modal-close"
            aria-label={t("common.close", { defaultValue: "Cerrar" })}
            onClick={onClose}
          >
            <span className="material-symbols-outlined">close</span>
          </button>
        </header>

        <div className="lt-missing-media-body">
          <DismissibleError message={error} onDismiss={() => setError(null)} />

          {/* Android: su selector de carpetas da un árbol content:// que el
              backend no puede recorrer con std::fs; allí queda «Buscar…». */}
          {canSearchFolder && entries?.length ? (
            <div className="lt-missing-media-folder">
              <button
                type="button"
                className="lt-dialog-button lt-dialog-button--primary"
                disabled={busyPath !== null}
                onClick={() =>
                  void run(FOLDER_BUSY_KEY, async () => {
                    const result = await onRelinkFromFolder!(null);
                    if (result) setFolderSummary(describeFolderResult(result));
                  })
                }
              >
                <span className="material-symbols-outlined" aria-hidden="true">
                  folder_open
                </span>
                {t("transport.missingMedia.searchFolder", {
                  defaultValue: "Buscar en una carpeta…",
                })}
              </button>
              <span className="lt-missing-media-folder-hint">
                {t("transport.missingMedia.searchFolderHint", {
                  defaultValue:
                    "Si moviste tus multitracks, elige la carpeta nueva: se enlazan todos de una vez, también los de sus subcarpetas.",
                })}
              </span>
            </div>
          ) : null}

          {folderSummary ? (
            <p className="lt-missing-media-folder-summary" role="status">
              {folderSummary}
            </p>
          ) : null}

          {entries === null ? (
            <p>{t("common.loading", { defaultValue: "Cargando…" })}</p>
          ) : entries.length === 0 ? (
            <p className="lt-missing-media-empty">
              {t("transport.missingMedia.allPresent", {
                defaultValue: "No falta ningún archivo. Todo en su sitio.",
              })}
            </p>
          ) : (
            <div className="lt-missing-media-groups">
              {groupBySong(entries).map((group) => (
                <section
                  key={group.song?.id ?? NO_SONG_KEY}
                  className="lt-missing-media-song"
                  aria-label={group.song?.name ?? noSongLabel}
                >
                  <header className="lt-missing-media-song-header">
                    <h3>{group.song?.name ?? noSongLabel}</h3>
                    <span className="lt-missing-media-song-count">
                      {t("transport.missingMedia.songCount", {
                        defaultValue: "{{count}} archivos",
                        count: group.entries.length,
                      })}
                    </span>
                    {canSearchFolder && group.song ? (
                      <button
                        type="button"
                        className="lt-dialog-button"
                        disabled={busyPath !== null}
                        onClick={() => {
                          const songId = group.song!.id;
                          void run(`${FOLDER_BUSY_KEY}:${songId}`, async () => {
                            const result = await onRelinkFromFolder!(songId);
                            if (result) setFolderSummary(describeFolderResult(result));
                          });
                        }}
                      >
                        <span className="material-symbols-outlined" aria-hidden="true">
                          folder_open
                        </span>
                        {t("transport.missingMedia.searchSongFolder", {
                          defaultValue: "Buscar en la carpeta de la canción…",
                        })}
                      </button>
                    ) : null}
                  </header>
                  <ul className="lt-missing-media-list">
                    {group.entries.map(renderEntry)}
                  </ul>
                </section>
              ))}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}

/** Clave del grupo de lo que no cae en ninguna canción. */
const NO_SONG_KEY = "\u0000no-song";

type SongGroup = {
  song: MissingMediaEntry["songs"][number] | null;
  entries: MissingMediaEntry[];
};

/**
 * Agrupa por la primera canción que usa cada archivo, en el orden en que
 * llegan (el backend ya los ordena por canción). Lo que no cae en ninguna,
 * aparte. Un archivo que usan varias canciones sale una vez, en la primera, y
 * dice cuáles más lo usan.
 */
function groupBySong(entries: MissingMediaEntry[]): SongGroup[] {
  const groups = new Map<string, SongGroup>();
  for (const entry of entries) {
    const song = entry.songs?.[0] ?? null;
    const key = song?.id ?? NO_SONG_KEY;
    const group = groups.get(key) ?? { song, entries: [] };
    group.entries.push(entry);
    groups.set(key, group);
  }
  return [...groups.values()];
}

/** Clave de `busyPath` mientras se busca en una carpeta. */
const FOLDER_BUSY_KEY = "\u0000folder";

/** Nombre de la carpeta que contiene `path`, para etiquetar un candidato. */
function parentFolderName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 2] ?? path;
}
