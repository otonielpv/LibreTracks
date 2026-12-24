import type { MarkerKind, SectionMarkerSummary, SongView } from "@libretracks/shared/models";

import { LOCALES, localesVersion } from "../../shared/i18n/resources";
import { markerKindLabel } from "./markerKinds";

/**
 * Marker names follow the language on screen.
 *
 * A marker's name is stored as text, written in whatever language the app
 * showed when it was created ("Coro 2"). Switching the app to English or
 * Portuguese left those names behind. Names that are just the kind's label in
 * some available language, optionally numbered ("Coro 2", "Chorus 2",
 * "Refrão 2"), are shown with the current language's label instead. A name the
 * user typed ("Coro final", "Solo de Juan") is left alone, and nothing is
 * rewritten on disk: this runs where the song enters the store.
 */

/** Kinds whose name is free text, never a label to translate. */
const FREE_TEXT_KINDS: ReadonlySet<MarkerKind> = new Set<MarkerKind>(["custom", "custom_cue"]);

type KindLabels = Partial<Record<MarkerKind, string>>;

let labelSets: Map<MarkerKind, Set<string>> | null = null;
let labelSetsVersion = -1;

function normalize(text: string): string {
  return text.trim().replace(/\s+/g, " ").toLocaleLowerCase();
}

function kindLabelsIn(code: string): KindLabels {
  const transport = (LOCALES[code] as { transport?: { markerKind?: KindLabels } } | undefined)
    ?.transport;
  return transport?.markerKind ?? {};
}

/** Every available language's label for each kind, plus the English fallback. */
function labelsByKind(): Map<MarkerKind, Set<string>> {
  if (labelSets && labelSetsVersion === localesVersion()) return labelSets;
  labelSetsVersion = localesVersion();
  labelSets = new Map();
  const add = (kind: MarkerKind, label: string | undefined) => {
    if (!label) return;
    let set = labelSets!.get(kind);
    if (!set) labelSets!.set(kind, (set = new Set()));
    set.add(normalize(label));
  };
  for (const code of Object.keys(LOCALES)) {
    for (const [kind, label] of Object.entries(kindLabelsIn(code))) {
      add(kind as MarkerKind, label);
    }
  }
  return labelSets;
}

function currentLabel(kind: MarkerKind, language: string): string {
  return kindLabelsIn(language)[kind] || markerKindLabel(kind);
}

/** The name to show for `marker` in `language` (a code with a locale file). */
export function localizedMarkerName(marker: SectionMarkerSummary, language: string): string {
  const kind = marker.kind;
  if (!kind || FREE_TEXT_KINDS.has(kind)) return marker.name;
  const match = /^(.*?)(?:\s+(\d+))?$/.exec(marker.name.trim());
  if (!match) return marker.name;
  const [, base, number] = match;
  if (!labelsByKind().get(kind)?.has(normalize(base))) return marker.name;
  const label = currentLabel(kind, language);
  return number ? `${label} ${number}` : label;
}

/**
 * `song` with its standard marker names in `language`. Returns the same object
 * when nothing changes, so store subscribers do not re-render for nothing.
 */
export function localizeSongMarkers(song: SongView | null, language: string | undefined) {
  if (!song?.sectionMarkers?.length || !language || !LOCALES[language]) return song;
  let changed = false;
  const sectionMarkers = song.sectionMarkers.map((marker) => {
    const name = localizedMarkerName(marker, language);
    if (name === marker.name) return marker;
    changed = true;
    return { ...marker, name };
  });
  return changed ? { ...song, sectionMarkers } : song;
}
