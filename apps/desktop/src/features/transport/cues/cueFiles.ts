import { open } from "@tauri-apps/plugin-dialog";

import { alertDialog } from "../../../shared/dialog/dialogService";
import i18n from "../../../shared/i18n";
import { formatStorageError, formatTransportError } from "../errors/formatTransportError";
import { isMobileApp, pickFilesForImport, readCueFiles } from "../desktopApi";
import { isCueFilePath } from "../library/dragDrop";
import { useCueImportStore } from "./cueImportStore";
import { useCueLibraryStore } from "./cueLibraryStore";
import type { TimelineDrop } from "./cueDropTarget";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

export const CUE_FILE_FILTER = ["ltcues", "mid", "midi", "alc", "als"];

/** Fichero → nombre sin extensión, para nombrar el pack. */
export function cueFileStem(path: string): string {
  const name = path.split(/[\\/]/).pop() ?? path;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}

/** Los ficheros que no se pudieron importar, por su nombre y no por su ruta. */
function reportUnreadableCues(names: string[], error?: unknown) {
  if (error) console.error("[lt] cue import failed:", error);
  void alertDialog(
    formatStorageError(String(error ?? ""), i18n.t) ??
      i18n.t("cues.importError", {
        files: names.map((name) => name.split(/[\\/]/).pop()).join(", "),
      }),
  );
}

/** Lee los ficheros; si no se puede, lo cuenta y devuelve `null`. */
async function readOrReport(paths: string[]) {
  try {
    return await readCueFiles(paths);
  } catch (error) {
    void recordFlowFailure("cues", error);
    reportUnreadableCues(paths, error);
    return null;
  }
}

/** «Importar…» del panel: elegir y abrir el diálogo de importación. */
export async function importCueFiles() {
  let paths: string[];
  try {
    paths = await pickCueFiles();
  } catch (error) {
    void recordFlowFailure("cues", error);
    await alertDialog(formatTransportError(error, i18n.t));
    return;
  }
  await previewCueFiles(paths);
}

/**
 * «Importar…» del panel. Escritorio: diálogo nativo. Móvil: el selector de
 * documentos (`.ltcues` no tiene tipo MIME conocido, así que no se
 * filtra por `accept` y se valida por extensión).
 */
export async function pickCueFiles(): Promise<string[]> {
  if (isMobileApp) {
    const files = await pickFilesForImport(true, false);
    const accepted = files.filter((file) =>
      CUE_FILE_FILTER.includes(file.name.split(".").pop()?.toLowerCase() ?? ""),
    );
    if (accepted.length < files.length) {
      reportUnreadableCues(files.filter((file) => !accepted.includes(file)).map((file) => file.name));
    }
    return accepted.map((file) => file.path);
  }
  const picked = await open({
    multiple: true,
    directory: false,
    filters: [{ name: "Cues", extensions: CUE_FILE_FILTER }],
  });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** Lee los ficheros y abre el diálogo de importación (nada se guarda aún). */
export async function previewCueFiles(
  paths: string[],
  regionId?: string | null,
  dropSeconds?: number | null,
) {
  if (paths.length === 0) return;
  const preview = await readOrReport(paths);
  if (!preview) return;
  useCueImportStore.getState().show({
    preview,
    defaultName: preview.packName?.trim() || cueFileStem(paths[0]),
    regionId,
    dropSeconds,
  });
}

/**
 * Soltar ficheros de cues sobre un carril MIDI o de automatización: se leen y
 * se colocan ahí, en el instante del drop (las reglas se ignoran).
 */
export async function placeCueFilesAt(paths: string[], drop: TimelineDrop, targetTrackId: string | null) {
  const handlers = useCueLibraryStore.getState().handlers;
  if (!handlers) return;
  const preview = await readOrReport(paths);
  if (!preview) return;
  await handlers.place(
    preview.items.map((item) => ({ item, atSeconds: Math.max(0, drop.dropSeconds) })),
    targetTrackId,
  );
}

export type CueDropContext = {
  paths: string[];
  position: { x: number; y: number };
  resolveDrop: (clientX: number, clientY: number) => TimelineDrop;
  isMidiTrack: (trackId: string) => boolean;
  isAutomationTrack: (trackId: string) => boolean;
  /** Canción bajo el punto (regla, Setlist o Compacta), si la hay. */
  regionAt: (clientX: number, clientY: number) => string | null;
  /** Canción que contiene un instante de vista (para soltar sobre el timeline). */
  regionAtSeconds?: (seconds: number) => string | null;
};

/**
 * Despacha un drop nativo de ficheros de cues. `true` = lo ha tomado. Un drop
 * mezclado con audio u otras cosas no pasa por aquí: lo rechaza la
 * clasificación («mixed»), como con los paquetes.
 */
export function routeCueDrop(context: CueDropContext): boolean {
  const { paths, position } = context;
  const element = document.elementFromPoint(position.x, position.y);
  const overPanel = !!element?.closest(".lt-cue-library");
  // D12: an .als counts as cues only over the panel or a MIDI/automation lane;
  // on an audio lane it stays the project import it always was.
  const laneTrackId = element?.closest(".lt-track-lane")?.closest("[data-track-id]")?.getAttribute("data-track-id");
  const overCueLane =
    !!laneTrackId && (context.isMidiTrack(laneTrackId) || context.isAutomationTrack(laneTrackId));
  const destination = overPanel || overCueLane ? "cues" : undefined;
  if (!paths.length || !paths.every((path) => isCueFilePath(path, destination))) return false;

  if (overPanel) {
    void previewCueFiles(paths);
    return true;
  }
  const regionId = context.regionAt(position.x, position.y);
  if (regionId) {
    void previewCueFiles(paths, regionId);
    return true;
  }
  const drop = context.resolveDrop(position.x, position.y);
  const track = drop.targetTrackId;
  if (drop.isOverTimeline && track && (context.isMidiTrack(track) || context.isAutomationTrack(track))) {
    void placeCueFilesAt(paths, drop, context.isMidiTrack(track) ? track : null);
    return true;
  }
  // Otro punto del timeline: el diálogo deja elegir entre guardar y colocar
  // aquí (con pista), y aplicar a la canción de ese instante si trae reglas.
  if (drop.isOverTimeline) {
    void previewCueFiles(paths, context.regionAtSeconds?.(drop.dropSeconds) ?? null, drop.dropSeconds);
  } else {
    void previewCueFiles(paths);
  }
  return true;
}
