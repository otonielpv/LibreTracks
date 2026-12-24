import { useTranslation } from "react-i18next";
import { BUNDLED_VOICE_LANGUAGES } from "@libretracks/shared/i18n/locales";

import { useLanguagesStore } from "./languagesStore";

/**
 * Under the voice-guide language: where to get more voices, or that the chosen
 * one (from a session of another device) is not here and English speaks.
 */
export function VoiceLanguageHint({ language }: { language: string }) {
  const { t } = useTranslation();
  const voices = useLanguagesStore((state) => state.voices);
  const here =
    BUNDLED_VOICE_LANGUAGES.some((option) => option.value === language) ||
    voices.includes(language);
  return (
    <span className="lt-voice-guide-custom-cues-hint" role={here ? undefined : "status"}>
      {t(here ? "languages.voiceHint" : "languages.voiceMissing")}
    </span>
  );
}
