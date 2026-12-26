import { useEffect } from "react";
import { DEFAULT_APP_SETTINGS, type AppSettings } from "@libretracks/shared/models";

import { useLanguagesStore } from "../../languages/languagesStore";
import { isGuestMirrorMode, isTauriApp } from "../desktopApi";
import { pendingAutoGuideLanguage } from "./autoGuideLanguage";

/**
 * Until someone picks a guide language, the guide speaks the interface's. A
 * guest shows the host's settings, which are not its own to change.
 */
export function useAutoGuideLanguage(
  settings: AppSettings,
  onChange: (
    patch: Pick<AppSettings, "voiceGuideLanguage" | "voiceGuideLanguageAuto">,
  ) => void,
) {
  const voices = useLanguagesStore((state) => state.voices);
  useEffect(() => {
    if (!isTauriApp || isGuestMirrorMode()) return;
    // Still the placeholder shown until the saved settings arrive: changing it
    // would write the defaults over them.
    if (settings === DEFAULT_APP_SETTINGS) return;
    const language = pendingAutoGuideLanguage(settings, voices);
    if (language) onChange({ voiceGuideLanguage: language, voiceGuideLanguageAuto: language });
  }, [settings, voices, onChange]);
}
