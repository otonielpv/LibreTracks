import { AUX_FADER_SCALE, dbToPosition, gainToDb } from "@libretracks/shared/faderScale";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { VolumeDbField } from "./VolumeDbField";

function dbAfterMovingTo(db: number, drag: boolean) {
  const onChange = vi.fn();
  const view = render(<VolumeDbField gain={0.1} scale={AUX_FADER_SCALE} ariaLabel="v" onChange={onChange} />);
  const fader = screen.getByRole("slider");
  if (drag) fireEvent.pointerDown(fader);
  fireEvent.change(fader, { target: { value: String(dbToPosition(db, AUX_FADER_SCALE)) } });
  view.unmount();
  return gainToDb(onChange.mock.calls[0][0]);
}

describe("VolumeDbField", () => {
  it("lets small corrections around 0 dB be dragged", () => {
    for (const db of [-1, -0.5, 0.5, 1]) {
      expect(Math.abs(dbAfterMovingTo(db, true) - db)).toBeLessThan(0.06);
    }
  });

  it("holds 0 dB under the hand, but not for the arrow keys", () => {
    expect(dbAfterMovingTo(0.2, true)).toBe(0);
    expect(dbAfterMovingTo(0.2, false)).toBeGreaterThan(0.1);
  });
});
