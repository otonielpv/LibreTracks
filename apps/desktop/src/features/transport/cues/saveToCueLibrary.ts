import i18n from "../../../shared/i18n";
import { useSongStore } from "../songStore";
import { useCueLibraryStore } from "./cueLibraryStore";

/** Lo que el timeline entiende por un elemento seleccionado. */
type TimelineItemRef = { kind: string; id: string };

/**
 * «Guardar en la biblioteca de cues» desde el menú de un clip MIDI o de un cue:
 * uno suelto se guarda como elemento; varios, como pack con sus reglas.
 */
export function saveItemsToCueLibrary(items: TimelineItemRef[]) {
  const handlers = useCueLibraryStore.getState().handlers;
  if (!handlers) return;
  void handlers.saveSelection({
    clipIds: items.filter((item) => item.kind === "midi").map((item) => item.id),
    cueIds: items.filter((item) => item.kind === "cue").map((item) => item.id),
  });
}

/**
 * «Exportar pista MIDI…» / «Exportar automatizaciones…»: todos los clips de una
 * pista MIDI, o todos los cues del carril de automatización, a un `.ltcues`.
 */
export function exportTrackCues(target: { trackId: string } | { automation: true }) {
  const handlers = useCueLibraryStore.getState().handlers;
  const song = useSongStore.getState().song;
  if (!handlers || !song) return;
  const clipIds =
    "trackId" in target
      ? (song.midiClips ?? []).filter((clip) => clip.trackId === target.trackId).map((clip) => clip.id)
      : [];
  const cueIds = "automation" in target ? (song.automationCues ?? []).map((cue) => cue.id) : [];
  const name =
    "trackId" in target
      ? (song.tracks.find((track) => track.id === target.trackId)?.name ?? "MIDI")
      : i18n.t("cues.export.automationName");
  void handlers.exportTrack({ clipIds, cueIds }, name);
}
