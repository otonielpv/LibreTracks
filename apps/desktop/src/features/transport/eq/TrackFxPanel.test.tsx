import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { TrackEq } from "@libretracks/shared/models";

import { TrackFxPanel } from "./TrackFxPanel";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const eq: TrackEq = { enabled: true, bands: [] };

describe("compresor y reverb de la pista", () => {
  it("encender el compresor lo guarda con sus valores por defecto", () => {
    const commit = vi.fn();
    render(<TrackFxPanel eq={eq} commit={commit} live={vi.fn()} />);
    fireEvent.click(screen.getAllByRole("checkbox")[0]);
    expect(commit).toHaveBeenCalledWith({
      enabled: true,
      bands: [],
      compressor: expect.objectContaining({ enabled: true, thresholdDb: -18, ratio: 3 }),
    });
  });

  it("un deslizador se oye mientras se arrastra y se guarda al soltar", () => {
    const commit = vi.fn();
    const live = vi.fn();
    const withReverb: TrackEq = { ...eq, reverb: { enabled: true, mix: 0.25, size: 0.6, damping: 0.5 } };
    render(<TrackFxPanel eq={withReverb} commit={commit} live={live} />);
    const mix = screen.getByLabelText("eq.fx.mix");
    fireEvent.change(mix, { target: { value: "0.5" } });
    expect(live).toHaveBeenLastCalledWith(expect.objectContaining({ reverb: expect.objectContaining({ mix: 0.5 }) }));
    expect(commit).not.toHaveBeenCalled();
    fireEvent.pointerUp(mix);
    expect(commit).toHaveBeenCalledWith(expect.objectContaining({ reverb: expect.objectContaining({ mix: 0.5 }) }));
  });
});
