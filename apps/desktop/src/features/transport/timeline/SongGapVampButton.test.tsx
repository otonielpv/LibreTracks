import { fireEvent, render, screen } from "@testing-library/react";
import type { TransportSnapshot } from "@libretracks/shared/models";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useTransportStore } from "../store";
import { SongGapVampButton } from "./SongGapVampButton";

describe("SongGapVampButton", () => {
  afterEach(() => useTransportStore.setState({ playback: null }));

  it.each([true, false])("flips the setting (on: %s)", (enabled) => {
    const onChange = vi.fn();
    render(<SongGapVampButton enabled={enabled} onChange={onChange} />);
    const button = screen.getByRole("button");
    expect(button.getAttribute("aria-pressed")).toBe(String(enabled));
    expect(button.classList.contains("is-on")).toBe(enabled);
    expect(button.classList.contains("is-holding")).toBe(false);
    fireEvent.click(button);
    expect(onChange).toHaveBeenCalledWith(!enabled);
  });

  it("stands out while the vamp holds", () => {
    useTransportStore.setState({ playback: { songGapVamp: true } as TransportSnapshot });
    render(<SongGapVampButton enabled onChange={() => {}} />);
    expect(screen.getByRole("button").classList.contains("is-holding")).toBe(true);
  });
});
