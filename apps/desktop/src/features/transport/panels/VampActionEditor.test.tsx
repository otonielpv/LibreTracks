import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { VampActionEditor, isValidVampAction } from "./VampActionEditor";

const t = (key: string) => key;

describe("VampActionEditor", () => {
  it("switches between the section and a number of bars", () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <VampActionEditor action={{ type: "startVamp" }} t={t} onChange={onChange} />,
    );
    expect(screen.queryByRole("spinbutton")).toBeNull();
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "bars" } });
    expect(onChange).toHaveBeenLastCalledWith({ type: "startVamp", bars: 4 });

    rerender(<VampActionEditor action={{ type: "startVamp", bars: 4 }} t={t} onChange={onChange} />);
    fireEvent.change(screen.getByRole("spinbutton"), { target: { value: "8" } });
    expect(onChange).toHaveBeenLastCalledWith({ type: "startVamp", bars: 8 });
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "section" } });
    expect(onChange).toHaveBeenLastCalledWith({ type: "startVamp" });
  });

  it("only accepts 1 to 64 whole bars", () => {
    expect(isValidVampAction({ type: "startVamp" })).toBe(true);
    expect(isValidVampAction({ type: "startVamp", bars: 0 })).toBe(false);
    expect(isValidVampAction({ type: "startVamp", bars: 2.5 })).toBe(false);
    expect(isValidVampAction({ type: "startVamp", bars: 65 })).toBe(false);
  });
});
