import { open } from "@tauri-apps/plugin-dialog";

import { alertDialog, confirmDialog, promptDialog } from "../../../shared/dialog/dialogService";
import i18n from "../../../shared/i18n";
import type { CustomVoiceCue } from "@libretracks/shared/models";

import {
  deleteCustomVoiceCue,
  importCustomVoiceCues,
  isMobileApp,
  pickFilesForImport,
  renameCustomVoiceCue,
} from "../desktopApi";
import { formatStorageError, formatTransportError } from "../errors/formatTransportError";
import { useCustomCuesStore } from "./customCuesStore";

/**
 * Añadir, renombrar y borrar anuncios personalizados. Los audios se eligen con
 * el selector del sistema y se copian a la carpeta de la app.
 */

const AUDIO_EXTENSIONS = ["wav", "flac", "mp3", "ogg", "m4a", "aac"];

async function pickAudios() {
  if (isMobileApp) return pickFilesForImport(true, true);
  const picked = await open({
    multiple: true,
    directory: false,
    filters: [{ name: "Audio", extensions: AUDIO_EXTENSIONS }],
  });
  return (picked ?? []).map((path) => ({ name: path.split(/[/\\]/).pop() ?? path, path }));
}

export async function reportCueError(error: unknown) {
  await alertDialog(
    formatStorageError(String(error), i18n.t) ?? formatTransportError(error, i18n.t),
  );
}

/** Elegir audios y guardarlos como anuncios. Cancelar no hace nada. */
export async function addCustomCues(): Promise<void> {
  try {
    const files = await pickAudios();
    if (files.length === 0) return;
    await importCustomVoiceCues(files);
  } catch (error) {
    await reportCueError(error);
  }
  // También tras un fallo: los anteriores al que falló sí se guardaron.
  await useCustomCuesStore.getState().refresh();
}

export async function removeCustomCue(cue: CustomVoiceCue): Promise<void> {
  const ok = await confirmDialog(
    i18n.t("transport.customCues.deleteConfirm", { name: cue.label }),
  );
  if (!ok) return;
  try {
    await deleteCustomVoiceCue(cue.name);
  } catch (error) {
    await reportCueError(error);
  }
  await useCustomCuesStore.getState().refresh();
}

/** Cambia el nombre de la lista; en blanco vuelve al del archivo. Las marcas
 * ya puestas conservan el suyo. */
export async function renameCustomCue(cue: CustomVoiceCue): Promise<void> {
  const label = await promptDialog(i18n.t("transport.customCues.renamePrompt"), cue.label);
  if (label === null || label.trim() === cue.label) return;
  try {
    await renameCustomVoiceCue(cue.name, label.trim());
  } catch (error) {
    await reportCueError(error);
  }
  await useCustomCuesStore.getState().refresh();
}
