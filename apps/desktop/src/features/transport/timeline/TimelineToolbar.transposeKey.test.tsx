import { act, fireEvent, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SongRegionSummary } from "@libretracks/shared/models";

import { testRegion } from "../setlist/testBindings";
import { createBackGuard } from "../mobile/backNavigation";
import { usePendingPitchStore } from "../tempo/pendingPitchStore";
import { TimelineToolbar } from "./TimelineToolbar";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const KEY_LABEL = "timelineToolbar.regionTransposeKeyAria";

function renderOpenTranspose(region: SongRegionSummary, onSelectedRegionTransposeChange = vi.fn()) {
  const props = {
    selectedRegion: region,
    selectedRegionEffectiveBpm: 120,
    globalJumpMode: "immediate",
    songJumpTrigger: "immediate",
    songTransitionMode: "instant",
    vampMode: "section",
    viewMode: "daw",
    midiLearnMode: null,
    isProjectEmpty: false,
    onSelectedRegionTransposeChange,
  } as unknown as ComponentProps<typeof TimelineToolbar>;
  render(<TimelineToolbar {...props} />);
  fireEvent.click(
    screen.getByRole("button", { name: "timelineToolbar.regionTransposeLabel settings" }),
  );
  return onSelectedRegionTransposeChange;
}

const keySelect = () => screen.getByRole("combobox", { name: KEY_LABEL }) as HTMLSelectElement;

beforeEach(() => {
  usePendingPitchStore.getState().clear();
});

describe("Region Transpose by target key", () => {
  it("shows the key the song sounds in and transposes to the one picked", () => {
    const onChange = renderOpenTranspose(testRegion("a", { key: "Am", transposeSemitones: 2 }));
    expect(keySelect().value).toBe("Bm");
    fireEvent.change(keySelect(), { target: { value: "Em" } });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(-5);
  });

  it("Android's Back closes the panel instead of leaving the app", () => {
    renderOpenTranspose(testRegion("a", { key: "Am" }));
    const guard = createBackGuard({ isPlaying: () => false, setExitHintVisible: () => undefined });
    let used = false;
    act(() => {
      used = guard.handleBack();
    });
    expect(used).toBe(true);
    expect(screen.queryByRole("combobox", { name: KEY_LABEL })).toBeNull();
    // Nothing else open: now it does leave.
    expect(guard.handleBack()).toBe(false);
  });

  it("follows a transpose that is prepared but not applied yet", () => {
    usePendingPitchStore.getState().setTranspose("a", -1);
    renderOpenTranspose(testRegion("a", { key: "C", transposeSemitones: 2 }));
    expect(keySelect().value).toBe("B");
  });

  it("a song without a key keeps the semitone stepper and says how to get the list", () => {
    renderOpenTranspose(testRegion("a", { key: null }));
    expect(screen.queryByRole("combobox", { name: KEY_LABEL })).toBeNull();
    expect(screen.getByText("timelineToolbar.regionTransposeNoKey")).toBeTruthy();
    expect(screen.getByRole("button", { name: "timelineToolbar.regionTransposeUpAria" })).toBeTruthy();
  });
});
