import { pickLanguage } from "@libretracks/shared/i18n/locales";
import type { AppSettings } from "@libretracks/shared/models";

import { resolveSettingsLanguage } from "../../../shared/i18n";
import { VOICE_GUIDE_LANGUAGE_OPTIONS } from "../panels/ClickGuideActionEditors";

/**
 * The language the voice guide should switch to so it matches the interface
 * (English when there is no voice for it), or null when there is nothing to
 * change: it already matches, or the user picked the guide language.
 */
export function pendingAutoGuideLanguage(
  settings: Pick<AppSettings, "locale" | "voiceGuideLanguage" | "voiceGuideLanguageAuto">,
): string | null {
  if (settings.voiceGuideLanguageAuto !== settings.voiceGuideLanguage) return null;
  const language = pickLanguage(
    [resolveSettingsLanguage(settings.locale)],
    VOICE_GUIDE_LANGUAGE_OPTIONS.map((option) => option.value),
  );
  return language === settings.voiceGuideLanguage ? null : language;
}
