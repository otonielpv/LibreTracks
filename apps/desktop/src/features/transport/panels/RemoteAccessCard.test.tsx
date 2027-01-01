import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { RemoteAccessCard } from "./RemoteAccessCard";

vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("./RemoteLayoutPicker", () => ({ RemoteLayoutPicker: () => null }));
vi.mock("../desktopApi", () => ({ isMobileApp: false }));

const toDataURL = vi.hoisted(() => vi.fn(async (url: string) => `data:${url}`));
vi.mock("qrcode", () => ({ default: { toDataURL } }));

const info = (...addresses: { network: string; origin: string }[]) =>
  ({
    localIp: "127.0.0.1",
    hostname: "pc",
    port: 3030,
    origin: addresses[0]?.origin ?? "http://127.0.0.1:3030",
    addresses,
  }) as never;
const cable = { network: "Ethernet", origin: "http://192.168.1.10:3030" };
const wifi = { network: "Wi-Fi", origin: "http://10.0.0.7:3030" };

describe("the remote's address in the desktop panel", () => {
  beforeEach(() => vi.clearAllMocks());

  it("never offers the loopback address", () => {
    render(<RemoteAccessCard remoteServerInfo={info()} />);
    expect(screen.getByRole("status").textContent).toBe("remoteAccess.noNetwork");
    expect(screen.queryByRole("link")).toBeNull();
    expect(toDataURL).not.toHaveBeenCalled();
  });

  it("asks nothing with a single network", () => {
    render(<RemoteAccessCard remoteServerInfo={info(wifi)} />);
    expect(screen.queryByRole("radio")).toBeNull();
  });

  it("lists every network and puts the chosen one in the code", async () => {
    const { rerender } = render(<RemoteAccessCard remoteServerInfo={info(cable, wifi)} />);
    await waitFor(() => expect(toDataURL.mock.lastCall?.[0]).toBe(cable.origin));
    fireEvent.click(screen.getByRole("radio", { name: "Wi-Fi · 10.0.0.7" }));
    await waitFor(() => expect(toDataURL.mock.lastCall?.[0]).toBe(wifi.origin));

    // That network goes away: back to one that exists.
    rerender(<RemoteAccessCard remoteServerInfo={info(cable)} />);
    await waitFor(() => expect(toDataURL.mock.lastCall?.[0]).toBe(cable.origin));
  });
});
