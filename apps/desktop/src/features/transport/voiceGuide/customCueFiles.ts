import { alertDialog, confirmDialog } from "../../../shared/dialog/dialogService";
import i18n from "../../../shared/i18n";
import type { CustomVoiceCue } from "@libretracks/shared/models";

import {
  deleteCustomVoiceCue,
  importCustomVoiceCues,
  pickFilesForImport,
} from "../desktopApi";
import { formatStorageError, formatTransportError } from "../errors/formatTransportError";
import { useCustomCuesStore } from "./customCuesStore";

/**
 * Los anuncios personalizados en móvil: ahí no hay un explorador que abra la
 * carpeta de datos de la app, así que los audios se eligen con el selector del
 * sistema y se borran desde la propia lista.
 */

async function report(error: unknown) {
  await alertDialog(
    formatStorageError(String(error), i18n.t) ?? formatTransportError(error, i18n.t),
  );
}

/** Elegir audios y guardarlos como anuncios. Cancelar no hace nada. */
export async function addCustomCues(): Promise<void> {
  try {
    const files = await pickFilesForImport(true, true);
    if (files.length === 0) return;
    await importCustomVoiceCues(files);
  } catch (error) {
    await report(error);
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
    await report(error);
  }
  await useCustomCuesStore.getState().refresh();
}
