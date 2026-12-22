import { open } from "@tauri-apps/plugin-dialog";

import type { SkippedImport, TransportSnapshot } from "@libretracks/shared/models";
import type { FolderRelinkResult } from "@libretracks/shared/desktopApi";
import {
  importStagedAudioFiles,
  isMobileApp,
  pickFilesForImport,
  pickLibraryPlace,
  relinkMissingFromFolder,
  removeMissingFile,
  resolveMissingFile,
} from "@libretracks/shared/desktopApi";

import { alertDialog } from "../../../shared/dialog/dialogService";
import { isVideoFilePath, SUPPORTED_VIDEO_EXTENSIONS } from "./dragDrop";

const AUDIO_EXTENSIONS = ["wav", "flac", "mp3", "ogg", "m4a", "aac", "aif", "aiff"];

/**
 * Volver a enlazar el audio que la sesión referencia y no está.
 *
 * Extraído de `TransportPanelContent` (el paso 08 del plan de feedback de
 * testers añadía un segundo manejador y el fichero rebasaba su presupuesto de
 * tamaño). Factory con inyección de dependencias, que es el patrón ya validado
 * en el repo — ver `tracks/trackHeaderHandlers.ts`.
 */
export type MissingMediaHandlerDeps = {
  runAction: (
    action: () => Promise<void>,
    options?: { busy?: boolean },
  ) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot) => void;
  refreshSongView: () => Promise<unknown>;
  refreshLibraryState: () => Promise<unknown>;
  setStatus: (message: string) => void;
  /** `t` de i18next, ya ligada. */
  savedMessage: () => string;
  /** Título del diálogo de escritorio y nombre de su filtro. */
  locateTitle: () => string;
  filterName: (isVideo: boolean) => string;
  /** El archivo elegido no se pudo leer. */
  skippedMessage: (skipped: SkippedImport[]) => string;
  /** Mensaje tras quitar de la sesión un fichero que falta. */
  removedMessage: () => string;
};

export function createMissingMediaHandlers(deps: MissingMediaHandlerDeps) {
  const {
    runAction,
    applyPlaybackSnapshot,
    refreshSongView,
    refreshLibraryState,
    setStatus,
    savedMessage,
    removedMessage,
    locateTitle,
    filterName,
    skippedMessage,
  } = deps;

  /** Cola común: repuntar, publicar, refrescar y avisar de que se guardó. */
  const relink = async (missingPath: string, replacementPath: string) => {
    const nextSnapshot = await resolveMissingFile(missingPath, replacementPath);
    applyPlaybackSnapshot(nextSnapshot);
    await Promise.all([refreshSongView(), refreshLibraryState()]);
    setStatus(savedMessage());
  };

  return {
    /**
     * Buscar el fichero a mano, con el selector de la plataforma.
     *
     * Android: el diálogo nativo devuelve un `content://`, no una ruta, y el
     * motor no sabe abrirlo — apuntar al fichero correcto "no hacía nada"
     * porque el clip quedaba repuntado a un URI ilegible. El selector de
     * documentos deja una copia privada y se trae el FICHERO a la carpeta `audio/` de la sesión
     * (el mismo camino por etapas que un import de biblioteca), y luego se
     * repunta el clip a esa copia.
     */
    async locateMissingFile(missingPath: string) {
      const isVideo = isVideoFilePath(missingPath);
      if (isMobileApp) {
        const [picked] = await pickFilesForImport(false, !isVideo);
        if (!picked) {
          return;
        }

        await runAction(
          async () => {
            const importedAssets = await importStagedAudioFiles([
              { fileName: picked.name, sourcePath: picked.path },
            ]);
            const relocated = importedAssets.assets[0];
            if (!relocated) {
              void alertDialog(skippedMessage(importedAssets.skipped));
              return;
            }
            await relink(missingPath, relocated.filePath);
          },
          { busy: true },
        );
        return;
      }

      await runAction(
        async () => {
          const selectedPath = await open({
            multiple: false,
            directory: false,
            title: locateTitle(),
            filters: [
              {
                name: filterName(isVideo),
                extensions: isVideo ? [...SUPPORTED_VIDEO_EXTENSIONS] : AUDIO_EXTENSIONS,
              },
            ],
          });
          if (typeof selectedPath !== "string") {
            return;
          }
          await relink(missingPath, selectedPath);
        },
        { busy: true },
      );
    },

    /**
     * Enlazar con un candidato que la búsqueda automática ya encontró.
     *
     * Es una ruta del sistema de ficheros que propuso el backend mirando
     * carpetas conocidas, así que no hace falta selector ni, en móvil, pasar
     * por el import por etapas: mismo camino corto en todas las plataformas.
     */
    /**
     * Quitar de la sesión un fichero que no va a volver: sus clips y su
     * entrada de la biblioteca. Deshacer devuelve los clips.
     */
    async removeMissingFile(missingPath: string) {
      await runAction(async () => {
        applyPlaybackSnapshot(await removeMissingFile(missingPath));
        await Promise.all([refreshSongView(), refreshLibraryState()]);
        setStatus(removedMessage());
      });
    },

    /**
     * The session was repointed elsewhere (collecting its files into the
     * folder): publish the snapshot and reload what shows the paths.
     */
    async applyRelinkedSnapshot(snapshot: TransportSnapshot) {
      applyPlaybackSnapshot(snapshot);
      await Promise.all([refreshSongView(), refreshLibraryState()]);
    },

    /**
     * Elegir una carpeta y volver a enlazar de una vez todo lo que falta y
     * está dentro (LIB-14). El selector es el de la biblioteca de carpetas:
     * en iOS guarda un marcador con permiso de la carpeta, así que lo
     * enlazado sigue sonando tras reiniciar. Con `songId`, solo lo que falta
     * en esa canción. `null` = cancelado. Los errores suben para que la
     * pantalla los muestre.
     */
    async relinkMissingFromFolder(
      songId: string | null = null,
    ): Promise<FolderRelinkResult | null> {
      const folder = await pickLibraryPlace();
      if (!folder) {
        return null;
      }
      const result = await relinkMissingFromFolder(folder, songId);
      if (result.snapshot) {
        applyPlaybackSnapshot(result.snapshot);
        await Promise.all([refreshSongView(), refreshLibraryState()]);
        setStatus(savedMessage());
      }
      return result;
    },

    async relinkMissingFile(missingPath: string, replacementPath: string) {
      await runAction(
        async () => {
          await relink(missingPath, replacementPath);
        },
        { busy: true },
      );
    },
  };
}
