import {
  captureCueItems,
  captureCuePack,
  deleteCueEntry,
  duplicateCueEntry,
  listCueLibrary,
  placeCueItems,
  saveCueItem,
  saveCuePack,
  updateCueItemMeta,
  applyCuePack,
  exportCuePack,
  type CueImportPreview,
  previewCuePack,
  type CueAssignment,
  type CueEntryKind,
  type CuePack,
  type CuePackPreview,
  type CuePlacementRequest,
  type SongView,
  type TransportSnapshot,
} from "../desktopApi";
import { useCueLibraryStore } from "./cueLibraryStore";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

/**
 * Acciones de la biblioteca de cues (plan cue-library, paso 07).
 *
 * Módulo propio: el monolito solo lo instancia. El estado volátil se lee por
 * getters para construir la factory una vez con `useMemo`.
 */
export type CueLibraryHandlerDeps = {
  runAction: (action: () => Promise<void>) => Promise<void>;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setStatus: (message: string) => void;
  translate: (key: string, options?: Record<string, unknown>) => string;
  refreshSongView: (options?: { sync?: boolean }) => Promise<unknown>;
  getSong: () => SongView | null;
  promptText: (message: string, initial: string) => Promise<string | null>;
};

/** Lo que el usuario tiene seleccionado en el timeline. */
export type CueSelection = { clipIds: string[]; cueIds: string[] };

let packCounter = 0;

export function createCueLibraryHandlers(deps: CueLibraryHandlerDeps) {
  const { runAction, applyPlaybackSnapshot, setStatus, translate, refreshSongView } = deps;
  const store = () => useCueLibraryStore.getState();

  async function load() {
    store().setLoading(true);
    try {
      store().setData(await listCueLibrary());
    } catch (error) {
      void recordFlowFailure("cues", error);
      setStatus(String(error));
    } finally {
      store().setLoading(false);
    }
  }

  /** Canción que contiene el primer elemento seleccionado (para sacar un pack). */
  function regionIdOf(selection: CueSelection): string | null {
    const song = deps.getSong();
    if (!song) return null;
    const first =
      song.midiClips?.find((clip) => selection.clipIds.includes(clip.id))?.timelineStartSeconds ??
      song.automationCues?.find((cue) => selection.cueIds.includes(cue.id))?.atSeconds;
    if (first == null) return null;
    return (
      song.regions.find((r) => first >= r.startSeconds && first < r.endSeconds)?.id ??
      song.regions[0]?.id ??
      null
    );
  }

  /** Guarda lo seleccionado: un elemento suelto, o un pack con reglas si son varios. */
  async function saveSelection(selection: CueSelection) {
    const total = selection.clipIds.length + selection.cueIds.length;
    if (total === 0) return;
    await runAction(async () => {
      if (total === 1) {
        const [item] = await captureCueItems(selection);
        store().setData(await saveCueItem(item));
        setStatus(translate("cues.status.itemSaved", { name: item.name }));
        return;
      }
      const regionId = regionIdOf(selection);
      if (!regionId) return;
      const pack = await captureCuePack({ regionId, ...selection });
      const name = await deps.promptText(translate("cues.packNamePrompt"), pack.name);
      if (!name?.trim()) return;
      store().setData(await saveCuePack({ ...pack, name: name.trim() }));
      setStatus(translate("cues.status.packSaved", { name: name.trim() }));
    });
  }

  async function rename(kind: CueEntryKind, id: string, current: string) {
    const name = (await deps.promptText(translate("cues.renamePrompt"), current))?.trim();
    if (!name || name === current) return;
    await runAction(async () => {
      store().setData(await updateCueItemMeta({ entryKind: kind, entryId: id, name }));
    });
  }

  async function setGroup(kind: CueEntryKind, id: string, current: string) {
    const group = await deps.promptText(translate("cues.groupPrompt"), current);
    if (group == null || group.trim() === current) return;
    await runAction(async () => {
      store().setData(await updateCueItemMeta({ entryKind: kind, entryId: id, group: group.trim() }));
    });
  }

  async function duplicate(kind: CueEntryKind, id: string) {
    await runAction(async () => store().setData(await duplicateCueEntry(kind, id)));
  }

  async function remove(kind: CueEntryKind, id: string) {
    await runAction(async () => store().setData(await deleteCueEntry(kind, id)));
  }

  /**
   * Coloca en la sesión. Si el backend pide asignar referencias (D5) no ha
   * tocado nada: se guarda la petición y se abre el diálogo.
   */
  async function place(
    requests: CuePlacementRequest[],
    targetTrackId: string | null,
    assignments?: CueAssignment[],
  ) {
    await runAction(async () => {
      const result = await placeCueItems({ requests, targetTrackId, assignments });
      if (result.outcome.needsAssignment.length > 0) {
        store().setPending({ requests, targetTrackId, unresolved: result.outcome.needsAssignment });
        return;
      }
      store().setPending(null);
      applyPlaybackSnapshot(result.snapshot);
      await refreshSongView({ sync: true });
      setStatus(
        translate("cues.status.placed", {
          count: result.outcome.midiClipsPlaced + result.outcome.cuesPlaced,
        }),
      );
    });
  }

  /** El diálogo «Asignar» confirmó: se reenvía con las decisiones. */
  async function confirmAssignment(assignments: CueAssignment[]) {
    const pending = store().pending;
    if (!pending) return;
    await place(pending.requests, pending.targetTrackId, assignments);
  }

  const findPack = (packId: string): CuePack | undefined =>
    store().data.packs.find((pack) => pack.id === packId);

  async function savePack(pack: CuePack) {
    await runAction(async () => {
      store().setData(await saveCuePack(pack));
    });
  }

  /** Qué haría el pack en esas canciones (nada se toca). */
  async function previewPack(packId: string, regionIds: string[]): Promise<CuePackPreview | null> {
    const pack = findPack(packId);
    if (!pack) return null;
    let preview: CuePackPreview | null = null;
    await runAction(async () => {
      preview = await previewCuePack({ pack, regionIds });
    });
    return preview;
  }

  /** La acción única de «Aplicar cues…» (D13): una canción, varias o el setlist. */
  async function applyPack(
    packId: string,
    regionIds: string[],
    assignments?: CueAssignment[],
    targetTrackId?: string | null,
  ) {
    const pack = findPack(packId);
    if (!pack) return;
    await runAction(async () => {
      const result = await applyCuePack({ pack, regionIds, assignments, targetTrackId: targetTrackId ?? null });
      applyPlaybackSnapshot(result.snapshot);
      await refreshSongView({ sync: true });
      setStatus(
        translate("cues.status.applied", {
          placed: result.outcome.midiClipsPlaced + result.outcome.cuesPlaced,
          kept: result.kept,
        }),
      );
    });
  }

  /** Exporta a `.ltcues` los clips y cues de una pista (o del carril de automatización). */
  async function exportTrack(selection: CueSelection, name: string) {
    const regionId = regionIdOf(selection);
    if (!regionId || selection.clipIds.length + selection.cueIds.length === 0) {
      setStatus(translate("cues.status.nothingToExport"));
      return;
    }
    await runAction(async () => {
      const pack = { ...(await captureCuePack({ regionId, ...selection })), name };
      if (await exportCuePack(pack)) setStatus(translate("cues.status.exported", { name }));
    });
  }

  /** «Guardar cues de esta canción como pack…»: pack deducido, listo para revisar. */
  async function capturePackForSong(regionId: string): Promise<CuePack | null> {
    const song = deps.getSong();
    let pack: CuePack | null = null;
    await runAction(async () => {
      const region = song?.regions.find((r) => r.id === regionId);
      const inRegion = (at: number) => !!region && at >= region.startSeconds && at < region.endSeconds;
      pack = await captureCuePack({
        regionId,
        clipIds: (song?.midiClips ?? []).filter((c) => inRegion(c.timelineStartSeconds)).map((c) => c.id),
        cueIds: (song?.automationCues ?? []).filter((c) => inRegion(c.atSeconds)).map((c) => c.id),
      });
    });
    return pack;
  }

  /**
   * Guarda lo leído de unos ficheros: sin reglas, cada elemento suelto
   * (`save_cue_item`); con reglas, un pack con sus elementos dentro. Devuelve el
   * pack guardado si lo hay.
   */
  async function saveImported(preview: CueImportPreview, name: string): Promise<CuePack | null> {
    let saved: CuePack | null = null;
    await runAction(async () => {
      if (preview.rules.length === 0) {
        for (const item of preview.items) store().setData(await saveCueItem(item));
        setStatus(translate("cues.status.imported", { count: preview.items.length }));
        return;
      }
      const draft: CuePack = {
        format: "libretracks-cues",
        version: 1,
        id: "",
        name,
        items: preview.items,
        rules: preview.rules,
        scenes: preview.scenes ?? [],
      };
      // El id se acuña aquí: buscar por nombre aplicaría el pack viejo si se
      // importa dos veces el mismo fichero.
      const id = `pack-${Date.now().toString(16)}-${(packCounter += 1).toString(16)}`;
      const data = await saveCuePack({ ...draft, id });
      store().setData(data);
      saved = data.packs.find((pack) => pack.id === id) ?? null;
      setStatus(translate("cues.status.imported", { count: preview.items.length }));
    });
    return saved;
  }

  /** Exporta un pack (o un item suelto como pack sin reglas) a `.ltcues`. */
  async function exportEntry(kind: CueEntryKind, id: string) {
    const data = store().data;
    const pack =
      kind === "pack"
        ? data.packs.find((p) => p.id === id)
        : (() => {
            const item = data.items.find((i) => i.id === id);
            return item
              ? ({ format: "libretracks-cues", version: 1, id: "", name: item.name, items: [item], rules: [], scenes: [] } as CuePack)
              : undefined;
          })();
    if (!pack) return;
    await exportPackFile(pack);
  }

  async function exportPackFile(pack: CuePack) {
    await runAction(async () => {
      if (await exportCuePack(pack)) setStatus(translate("cues.status.exported", { name: pack.name }));
    });
  }

  function cancelAssignment() {
    store().setPending(null);
  }

  return {
    load,
    saveSelection,
    rename,
    setGroup,
    duplicate,
    remove,
    place,
    confirmAssignment,
    cancelAssignment,
    savePack,
    previewPack,
    applyPack,
    capturePackForSong,
    saveImported,
    exportTrack,
    exportEntry,
    exportPackFile,
  };
}

export type CueLibraryHandlers = ReturnType<typeof createCueLibraryHandlers>;
