/** How this musician reads the lyrics, kept in this browser: capo, own key and
 * spelling (`personalChords`), and fonts and colour (`chartStyle`). */
import { useCallback, useState } from "react";
import {
  DEFAULT_CHART_STYLE,
  parseChartStyle,
  type ChartStyle,
} from "@libretracks/shared/charts/chartStyle";
import {
  chordPrefsFor,
  parsePersonalChordStore,
  withChordPrefs,
  type AccidentalPreference,
  type ChordPrefs,
  type PersonalChordStore,
} from "@libretracks/shared/charts/personalChords";

export const PERSONAL_CHORDS_KEY = "libretracks.remote.lyrics.personalChords";
export const LYRICS_STYLE_KEY = "libretracks.remote.lyrics.style";

function read(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: unknown) {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Storage blocked: lasts while the page is open.
  }
}

export function usePersonalChords(songId: string | null) {
  const [store, setStore] = useState<PersonalChordStore>(() => parsePersonalChordStore(read(PERSONAL_CHORDS_KEY)));

  const save = useCallback((next: PersonalChordStore) => {
    write(PERSONAL_CHORDS_KEY, next);
    setStore(next);
  }, []);

  return {
    prefs: chordPrefsFor(store, songId),
    accidentals: store.accidentals,
    setPrefs: (prefs: ChordPrefs) => {
      if (songId) save(withChordPrefs(store, songId, prefs));
    },
    setAccidentals: (accidentals: AccidentalPreference) => save({ ...store, accidentals }),
  };
}

export type PersonalChords = ReturnType<typeof usePersonalChords>;

export function useLyricsStyle() {
  const [style, setStyle] = useState<ChartStyle>(() => parseChartStyle(read(LYRICS_STYLE_KEY)));

  const save = useCallback((next: ChartStyle) => {
    write(LYRICS_STYLE_KEY, next);
    setStyle(next);
  }, []);

  return {
    style,
    update: (patch: Partial<ChartStyle>) => save({ ...style, ...patch }),
    reset: () => save(DEFAULT_CHART_STYLE),
  };
}
