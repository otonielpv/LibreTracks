import {
  browserLanguagePreferences,
  pickLanguage,
  voiceLanguageOptions,
} from "@libretracks/shared/i18n/locales";
import type { AppSettings } from "@libretracks/shared/models";

import { resolveSettingsLanguage } from "../../../shared/i18n";

/**
 * The language the voice guide should switch to so it matches the interface
 * (English when there is no voice for it), or null when there is nothing to
 * change: it already matches, or the user picked the guide language.
 *
 * Settings from before `voiceGuideLanguageAuto` do not say whether anybody
 * picked the language. When it is the interface's own, that same language is
 * returned so it gets recorded as automatic and follows from then on; when it
 * is another one it may be a choice, and it stays.
 */
export function pendingAutoGuideLanguage(
  settings: Pick<AppSettings, "locale" | "voiceGuideLanguage" | "voiceGuideLanguageAuto">,
  downloadedVoices: readonly string[] = [],
): string | null {
  const current = settings.voiceGuideLanguage;
  if (settings.voiceGuideLanguageAuto == null) {
    // The language asked for, not the one on screen: until a downloaded one
    // loads the interface is in English, which would match by accident.
    const wanted = settings.locale ?? browserLanguagePreferences()[0] ?? "";
    return baseLanguage(wanted) === baseLanguage(current) ? current : null;
  }
  if (settings.voiceGuideLanguageAuto !== current) return null;
  const language = pickLanguage(
    [resolveSettingsLanguage(settings.locale)],
    voiceLanguageOptions(downloadedVoices).map((option) => option.value),
  );
  return language === current ? null : language;
}

/** `pt-BR` and `pt` are the same language for the guide. */
const baseLanguage = (code: string) => code.toLowerCase().split(/[-_]/)[0];
