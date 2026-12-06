// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { BlockedAudioDriver } from "@libretracks/shared/models";
import { BlockedAudioDriversField } from "./BlockedAudioDriversField";

/**
 * A driver that crashed the probe process is hidden from the device list. The
 * user must see which one and why, and be able to try it again: nothing is
 * hidden silently.
 */
const getBlockedAudioDrivers = vi.fn<() => Promise<BlockedAudioDriver[]>>();
const unblockAudioDriver = vi.fn<(backend: string, deviceName: string) => Promise<boolean>>();

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@libretracks/shared/desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@libretracks/shared/desktopApi")>()),
  getBlockedAudioDrivers: () => getBlockedAudioDrivers(),
  unblockAudioDriver: (backend: string, deviceName: string) =>
    unblockAudioDriver(backend, deviceName),
}));

const badDriver: BlockedAudioDriver = {
  backend: "ASIO",
  deviceName: "Generic Low Latency ASIO Driver",
  reason: "cerró el proceso de sondeo (código 0xC0000409)",
  blockedAt: 1,
  appVersion: "1.18.2",
};

describe("BlockedAudioDriversField", () => {
  beforeEach(() => {
    getBlockedAudioDrivers.mockReset();
    unblockAudioDriver.mockReset();
  });
  afterEach(cleanup);

  it("renders nothing when no driver is blocked", async () => {
    getBlockedAudioDrivers.mockResolvedValue([]);
    const { container } = render(
      <BlockedAudioDriversField refreshKey={0} onRefreshAudioDevices={() => {}} />,
    );
    await waitFor(() => expect(getBlockedAudioDrivers).toHaveBeenCalled());
    expect(container.firstChild).toBeNull();
  });

  it("lists each blocked driver with its reason", async () => {
    getBlockedAudioDrivers.mockResolvedValue([badDriver]);
    render(<BlockedAudioDriversField refreshKey={0} onRefreshAudioDevices={() => {}} />);
    expect(await screen.findByText("ASIO · Generic Low Latency ASIO Driver")).toBeTruthy();
    expect(screen.getByText(badDriver.reason)).toBeTruthy();
  });

  it("reads the list again when the device list was fetched again", async () => {
    getBlockedAudioDrivers.mockResolvedValue([]);
    const { rerender } = render(
      <BlockedAudioDriversField refreshKey={[]} onRefreshAudioDevices={() => {}} />,
    );
    await waitFor(() => expect(getBlockedAudioDrivers).toHaveBeenCalledTimes(1));
    // The Settings-open scan just blocked a driver.
    getBlockedAudioDrivers.mockResolvedValue([badDriver]);
    rerender(<BlockedAudioDriversField refreshKey={[]} onRefreshAudioDevices={() => {}} />);
    expect(await screen.findByText(badDriver.reason)).toBeTruthy();
  });

  it("try again unblocks that driver and forces a device scan", async () => {
    getBlockedAudioDrivers.mockResolvedValue([badDriver]);
    unblockAudioDriver.mockResolvedValue(true);
    const refresh = vi.fn();
    render(<BlockedAudioDriversField refreshKey={0} onRefreshAudioDevices={refresh} />);

    fireEvent.click(
      await screen.findByRole("button", {
        name: "transport.settingsModal.blockedAudioDriverRetry",
      }),
    );

    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(unblockAudioDriver).toHaveBeenCalledWith("ASIO", "Generic Low Latency ASIO Driver");
    expect(screen.queryByText(badDriver.reason)).toBeNull();
  });
});
