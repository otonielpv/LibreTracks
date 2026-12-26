import { fireEvent, render, screen } from "@testing-library/react";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

import { DEFAULT_APP_SETTINGS } from "@libretracks/shared/models";
import { MetronomePopover } from "./MetronomePopover";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { defaultValue?: string }) =>
      options?.defaultValue ?? key,
  }),
}));

vi.mock("./PopoverShell", () => ({
  PopoverShell: ({ children }: { children: React.ReactNode }) => children,
}));

describe("MetronomePopover", () => {
  function renderCompoundToggle(metronomeAccentEnabled: boolean) {
    const onSoundChange = vi.fn();
    render(
      <MetronomePopover
        open
        anchorRef={createRef<HTMLButtonElement>()}
        settings={{ ...DEFAULT_APP_SETTINGS, metronomeAccentEnabled }}
        routeOptions={[]}
        volumeDraft={1}
        onClose={vi.fn()}
        onEnabledChange={vi.fn()}
        onOutputChange={vi.fn()}
        onVolumeDraftChange={vi.fn()}
        onCommitVolume={vi.fn()}
        onSoundChange={onSoundChange}
      />,
    );
    const toggle = screen.getByRole("checkbox", {
      name: "transport.settingsModal.metronomeCompoundAccents",
    }) as HTMLInputElement;
    return { toggle, onSoundChange };
  }

  it("turns on the accents of the main beats in compound meters", () => {
    const { toggle, onSoundChange } = renderCompoundToggle(true);
    expect(toggle.checked).toBe(false);
    fireEvent.click(toggle);
    expect(onSoundChange).toHaveBeenCalledWith({ metronomeCompoundAccents: true });
  });

  it("the compound accents need the accent on", () => {
    expect(renderCompoundToggle(false).toggle.disabled).toBe(true);
  });

  it("allows disabling the accented click", () => {
    const onSoundChange = vi.fn();

    render(
      <MetronomePopover
        open
        anchorRef={createRef<HTMLButtonElement>()}
        settings={{ ...DEFAULT_APP_SETTINGS, metronomeAccentEnabled: true }}
        routeOptions={[]}
        volumeDraft={1}
        onClose={vi.fn()}
        onEnabledChange={vi.fn()}
        onOutputChange={vi.fn()}
        onVolumeDraftChange={vi.fn()}
        onCommitVolume={vi.fn()}
        onSoundChange={onSoundChange}
      />,
    );

    fireEvent.click(screen.getByRole("checkbox", { name: "Accent enabled" }));

    expect(onSoundChange).toHaveBeenCalledWith({
      metronomeAccentEnabled: false,
    });
  });
});
