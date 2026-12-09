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
  type CueAssignment,
  type CueEntryKind,
  type CuePlacementRequest,
  type SongView,
  type TransportSnapshot,
} from "../desktopApi";
import { useCueLibraryStore } from "./cueLibraryStore";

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

export function createCueLibraryHandlers(deps: CueLibraryHandlerDeps) {
  const { runAction, applyPlaybackSnapshot, setStatus, translate, refreshSongView } = deps;
  const store = () => useCueLibraryStore.getState();

  async function load() {
    store().setLoading(true);
    try {
      store().setData(await listCueLibrary());
    } catch (error) {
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
  };
}

export type CueLibraryHandlers = ReturnType<typeof createCueLibraryHandlers>;
