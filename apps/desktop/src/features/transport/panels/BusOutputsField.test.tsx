import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { DEFAULT_APP_SETTINGS, normalizeAppSettings } from "@libretracks/shared/models";

import { BusOutputsField } from "./BusOutputsField";
import { busOutputChoices } from "./busOutputs";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

describe("busOutputChoices", () => {
  it("keeps the usual pairs when both are automatic", () => {
    const { master, monitor } = busOutputChoices([0, 1, 2, 3], "auto", "auto");
    expect(master.automatic).toBe("ext:0-1");
    expect(monitor.automatic).toBe("ext:2-3");
  });

  it("never offers the Monitor a channel the Master uses", () => {
    const { monitor } = busOutputChoices([0, 1, 2, 3, 4, 5], "ext:2-3", "auto");
    expect(monitor.options).toEqual(["ext:0-1", "ext:4-5"]);
    expect(monitor.automatic).toBe("ext:0-1");
  });

  it("flags saved outputs that cannot be used now", () => {
    const missing = busOutputChoices([0, 1], "ext:4-5", "ext:2-3");
    expect(missing.master.unavailable).toBe(true);
    expect(missing.monitor).toEqual({ options: [], automatic: null, unavailable: true });
    // The Master wins a shared channel.
    expect(busOutputChoices([0, 1, 2, 3], "ext:2-3", "ext:2-3").monitor.unavailable).toBe(true);
  });
});

it("reports the chosen output of each bus", () => {
  const onChange = vi.fn();
  render(
    <BusOutputsField
      masterOutput="auto"
      monitorOutput="auto"
      enabledChannels={[0, 1, 2, 3, 4, 5]}
      onChange={onChange}
    />,
  );
  const [master, monitor] = screen.getAllByRole("combobox");
  fireEvent.change(master, { target: { value: "ext:4-5" } });
  expect(onChange).toHaveBeenLastCalledWith({ masterOutput: "ext:4-5" });
  fireEvent.change(monitor, { target: { value: "ext:2-3" } });
  expect(onChange).toHaveBeenLastCalledWith({ monitorOutput: "ext:2-3" });
});

it("is automatic by default, for old settings and for garbage", () => {
  const { masterOutput: _master, monitorOutput: _monitor, ...legacy } = DEFAULT_APP_SETTINGS;
  const old = normalizeAppSettings(legacy as typeof DEFAULT_APP_SETTINGS);
  expect([old.masterOutput, old.monitorOutput]).toEqual(["auto", "auto"]);
  const saved = normalizeAppSettings({
    ...DEFAULT_APP_SETTINGS,
    masterOutput: "ext:4-5",
    monitorOutput: "ext:3",
  });
  expect([saved.masterOutput, saved.monitorOutput]).toEqual(["ext:4-5", "auto"]);
});
