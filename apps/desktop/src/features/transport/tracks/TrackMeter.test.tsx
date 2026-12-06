import { act, render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useSongStore } from "../songStore";
import { useMeterStore } from "../meterStore";
import { TrackMeter, channelPeaks } from "./TrackMeter";

function channels(container: HTMLElement) {
  return [...container.querySelectorAll<HTMLElement>(".lt-track-meter-channel")].map(
    (channel) => ({
      bar: channel.querySelector<HTMLElement>(".lt-track-meter-bar")!,
      clip: channel.querySelector<HTMLElement>(".lt-track-meter-clip")!,
    }),
  );
}

describe("channelPeaks", () => {
  it("keeps left and right apart instead of folding them into one peak", () => {
    expect(channelPeaks({ leftPeak: 0.9, rightPeak: 0.1 })).toEqual([0.9, 0.1]);
  });
});

describe("TrackMeter", () => {
  beforeEach(() => {
    useMeterStore.setState({ meters: {} });
    useSongStore.setState({ song: null });
  });

  // «Convertir a mono»: one bar, back to two when the track returns to stereo.
  it("shows one channel for a track converted to mono", () => {
    const songWith = (mono: boolean) =>
      ({ tracks: [{ id: "drums", channelMode: mono ? "mono" : "stereo" }] }) as never;
    useSongStore.setState({ song: songWith(true) });
    const { container } = render(<TrackMeter trackId="drums" />);
    expect(channels(container)).toHaveLength(1);

    act(() => useSongStore.setState({ song: songWith(false) }));
    expect(channels(container)).toHaveLength(2);
  });

  it("draws one bar per channel", () => {
    useMeterStore.setState({
      meters: { drums: { leftPeak: 0.8, rightPeak: 0 } },
    });
    const { container } = render(<TrackMeter trackId="drums" />);

    const [left, right] = channels(container);
    expect(channels(container)).toHaveLength(2);
    // A panned-left signal fills the left bar and leaves the right one empty.
    expect(left.bar.style.clipPath).not.toBe(right.bar.style.clipPath);
  });

  // Fuera de pantalla no se anima; al volver muestra el nivel de ese momento.
  it("stops painting while off screen and reseats on the current level", () => {
    let report: ((visible: boolean) => void) | null = null;
    class FakeObserver {
      constructor(private readonly callback: IntersectionObserverCallback) {}
      observe(target: Element) {
        report = (visible) =>
          this.callback(
            [{ target, isIntersecting: visible } as IntersectionObserverEntry],
            this as unknown as IntersectionObserver,
          );
      }
      unobserve() {}
      disconnect() {}
    }
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    try {
      const { container, unmount } = render(<TrackMeter trackId="drums" />);
      const [left] = channels(container);
      const idle = left.bar.style.clipPath;

      act(() => report!(false));
      act(() => {
        useMeterStore.setState({ meters: { drums: { leftPeak: 0.8, rightPeak: 0.8 } } });
      });
      expect(left.bar.style.clipPath).toBe(idle);

      act(() => report!(true));
      expect(left.bar.style.clipPath).not.toBe(idle);
      unmount();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("lights the clip only on the channel that clips", async () => {
    const { container } = render(<TrackMeter trackId="drums" />);

    act(() => {
      useMeterStore.setState({
        meters: { drums: { leftPeak: 1.2, rightPeak: 0.1 } },
      });
    });

    const [left, right] = channels(container);
    await waitFor(() => expect(left.clip.style.opacity).toBe("1"));
    expect(right.clip.style.opacity).toBe("0");
  });
});
