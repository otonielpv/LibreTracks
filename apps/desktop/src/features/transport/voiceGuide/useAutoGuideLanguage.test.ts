import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DEFAULT_APP_SETTINGS } from "@libretracks/shared/models";

import { useAutoGuideLanguage } from "./useAutoGuideLanguage";

vi.mock("../desktopApi", () => ({ isTauriApp: true, isGuestMirrorMode: () => false }));

it("waits for the saved settings, then follows the interface in old ones", () => {
  const navigatorLanguage = vi.spyOn(navigator, "languages", "get").mockReturnValue(["es-ES"]);
  const onChange = vi.fn();
  const { rerender } = renderHook(({ settings }) => useAutoGuideLanguage(settings, onChange), {
    initialProps: { settings: DEFAULT_APP_SETTINGS },
  });
  // Writing now would save the defaults over the user's settings.
  expect(onChange).not.toHaveBeenCalled();

  const loaded = { ...DEFAULT_APP_SETTINGS, locale: "es" };
  rerender({ settings: loaded });
  expect(onChange).toHaveBeenCalledWith({
    voiceGuideLanguage: "es",
    voiceGuideLanguageAuto: "es",
  });

  onChange.mockClear();
  rerender({ settings: { ...loaded, voiceGuideLanguageAuto: "es" } });
  expect(onChange).not.toHaveBeenCalled();
  rerender({ settings: { ...loaded, locale: "en", voiceGuideLanguageAuto: "es" } });
  expect(onChange).toHaveBeenCalledWith({
    voiceGuideLanguage: "en",
    voiceGuideLanguageAuto: "en",
  });
  navigatorLanguage.mockRestore();
});
