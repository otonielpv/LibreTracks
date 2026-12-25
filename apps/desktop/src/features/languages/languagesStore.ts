import { useMemo } from "react";
import { create } from "zustand";
import {
  BUNDLED_LANGUAGES,
  voiceLanguageOptions,
  type VoiceLanguageOption,
} from "@libretracks/shared/i18n/locales";
import type { LanguageCatalogEntry, LanguagePackKind } from "@libretracks/shared/models";

/**
 * Languages downloaded from the `libretracks-languages` repo: interface texts
 * and voice-guide recordings, each on its own. The backend keeps them on disk
 * (commands/languages.rs); this store says what there is and `languagePacks.ts`
 * changes it.
 */
type LanguagesState = {
  /** Codes offered as interface language, bundled ones included. */
  interfaceLanguages: readonly string[];
  /** Codes with downloaded recordings. */
  voices: readonly string[];
  /** `null` until the list is asked for: opening Settings uses no network. */
  catalog: LanguageCatalogEntry[] | null;
  offline: boolean;
  loadingCatalog: boolean;
  /** The pack being downloaded or removed; one at a time. */
  busy: { code: string; kind: LanguagePackKind; percent: number } | null;
  error: unknown;
  /** Show the "there are updates" toast (languageUpdates.ts). */
  updateNotice: boolean;
};

export const INITIAL_LANGUAGES_STATE: LanguagesState = {
  interfaceLanguages: BUNDLED_LANGUAGES,
  voices: [],
  catalog: null,
  offline: false,
  loadingCatalog: false,
  busy: null,
  error: null,
  updateNotice: false,
};

export const useLanguagesStore = create<LanguagesState>()(() => INITIAL_LANGUAGES_STATE);

export function useInterfaceLanguages(): readonly string[] {
  return useLanguagesStore((state) => state.interfaceLanguages);
}

/** Voices to offer for the guide: bundled, downloaded and the one in use. */
export function useVoiceLanguageOptions(current?: string | null): VoiceLanguageOption[] {
  const voices = useLanguagesStore((state) => state.voices);
  return useMemo(() => voiceLanguageOptions(voices, current), [voices, current]);
}
