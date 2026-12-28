import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { SongVolumeActionEditor } from "./SongVolumeActionEditor";

const t = (key: string) => key;
const label = "transport.automation.songVolumeLabel";

describe("SongVolumeActionEditor", () => {
  it("edits the volume in dB, up to +10, and the ramp", () => {
    const onChange = vi.fn();
    render(<SongVolumeActionEditor action={{ type: "setSongVolume", volume: 1 }} t={t} onChange={onChange} />);

    const typed = screen.getByRole("spinbutton", { name: `${label} (dB)` });
    fireEvent.change(typed, { target: { value: "-6" } });
    expect(onChange.mock.lastCall?.[0].volume).toBeCloseTo(0.501, 3);
    fireEvent.change(typed, { target: { value: "40" } });
    fireEvent.blur(typed);
    expect(onChange.mock.lastCall?.[0].volume).toBeLessThanOrEqual(10 ** (10 / 20) + 1e-9);

    fireEvent.change(screen.getByRole("slider"), { target: { value: "0" } });
    expect(onChange.mock.lastCall?.[0].volume).toBe(0);

    fireEvent.change(screen.getAllByRole("spinbutton")[1], { target: { value: "2" } });
    expect(onChange.mock.lastCall?.[0]).toEqual({ type: "setSongVolume", volume: 1, rampSeconds: 2 });
  });
});
