import {
  act,
  en,
  fireEvent,
  renderApp,
  screen,
  useTransportStore,
  waitFor,
} from "../test/testUtils";
import { afterEach, beforeEach } from "vitest";

import { useKeybindingStore } from "../features/transport/keyboard/keybindingStore";

const press = (key: string) =>
  act(async () => {
    fireEvent.keyDown(window, { key });
  });

describe("App / live shortcuts", () => {
  beforeEach(() => {
    useKeybindingStore.setState({
      overrides: {
        "live.toggleVamp": "V",
        "live.toggleMetronome": "K",
        "live.markerJumpNextSection": "J",
        "edit.createMarker": "M",
      },
    });
  });
  afterEach(() => useKeybindingStore.setState({ overrides: {} }));

  it("run the same actions as the on-screen buttons", async () => {
    const api = await import("../features/transport/desktopApi");
    await renderApp();

    await press("v");
    await waitFor(() =>
      expect(useTransportStore.getState().playback?.activeVamp).toBeTruthy(),
    );

    const metronome = vi.mocked(api.setMetronomeEnabledRealtime);
    metronome.mockClear();
    await press("k");
    await waitFor(() => expect(metronome).toHaveBeenCalledTimes(1));
    const first = metronome.mock.calls[0][0];
    await press("k");
    await waitFor(() => expect(metronome).toHaveBeenLastCalledWith(!first));

    const saveSettings = vi.mocked(api.updateAudioSettings);
    saveSettings.mockClear();
    await press("j");
    await waitFor(() =>
      expect(saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ globalJumpMode: "next_section" }),
      ),
    );

    // The playhead sits on the Intro section, so it offers the cue lane, as
    // the ruler menu does.
    await press("m");
    expect(
      await screen.findByText(en.transport.markerCollision.askCue),
    ).toBeTruthy();
  });
});
