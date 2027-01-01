import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LibraryLayout } from "@libretracks/shared/remoteLayouts";

import { RemoteAccessCard } from "./RemoteAccessCard";

vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: (key: string) => key }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const toDataURL = vi.fn(async (url: string) => `data:${url}`);
vi.mock("qrcode", () => ({ default: { toDataURL: (url: string) => toDataURL(url) } }));

const api = vi.hoisted(() => ({
  isTauriApp: true,
  isMobileApp: false,
  listRemoteLayouts: vi.fn(),
  renameRemoteLayout: vi.fn(),
  deleteRemoteLayout: vi.fn(),
  listenToRemoteLayouts: vi.fn(),
}));
vi.mock("../desktopApi", () => api);

const dialogs = vi.hoisted(() => ({ confirmDialog: vi.fn(), promptDialog: vi.fn() }));
vi.mock("../../../shared/dialog/dialogService", () => dialogs);

const layout = (id: string, name: string): LibraryLayout => ({ id, name, updatedAt: 1, layout: {} });
const info = {
  origin: "http://10.0.0.2:3030",
  addresses: [{ network: "Wi-Fi", origin: "http://10.0.0.2:3030" }],
  localHostnameOrigin: "http://pc.local:3030",
  hostname: "pc",
  port: 3030,
} as never;

let push: (layouts: LibraryLayout[]) => void = () => {};

async function open() {
  render(<RemoteAccessCard remoteServerInfo={info} />);
  await screen.findByRole("option", { name: "Bajista" });
  return screen.getByRole("combobox");
}

const links = () => screen.getAllByRole("link").map((link) => link.getAttribute("href"));

describe("remote layouts in the desktop panel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.listRemoteLayouts.mockResolvedValue([layout("l1", "Bajista")]);
    api.listenToRemoteLayouts.mockImplementation(async (handler: typeof push) => {
      push = handler;
      return () => {};
    });
  });

  it("puts the chosen layout in the code and in both links", async () => {
    const select = await open();
    expect(links()).toEqual(["http://10.0.0.2:3030", "http://pc.local:3030"]);

    fireEvent.change(select, { target: { value: "builtin-singer" } });
    await waitFor(() => expect(toDataURL).toHaveBeenLastCalledWith("http://10.0.0.2:3030/?layout=builtin-singer"));
    expect(links()).toEqual([
      "http://10.0.0.2:3030/?layout=builtin-singer",
      "http://pc.local:3030/?layout=builtin-singer",
    ]);
    expect(screen.queryByRole("button", { name: "remoteAccess.layouts.delete" })).toBeNull();
  });

  it("renames a saved one", async () => {
    fireEvent.change(await open(), { target: { value: "l1" } });
    dialogs.promptDialog.mockResolvedValue(" Bajo ");
    api.renameRemoteLayout.mockResolvedValue([layout("l1", "Bajo")]);
    fireEvent.click(screen.getByRole("button", { name: "remoteAccess.layouts.rename" }));
    await screen.findByRole("option", { name: "Bajo" });
    expect(api.renameRemoteLayout).toHaveBeenCalledWith("l1", "Bajo");
  });

  it("deletes only once confirmed, and the code stops pointing to it", async () => {
    fireEvent.change(await open(), { target: { value: "l1" } });
    const remove = () => fireEvent.click(screen.getByRole("button", { name: "remoteAccess.layouts.delete" }));
    dialogs.confirmDialog.mockResolvedValueOnce(false);
    await act(async () => remove());
    expect(api.deleteRemoteLayout).not.toHaveBeenCalled();

    dialogs.confirmDialog.mockResolvedValueOnce(true);
    api.deleteRemoteLayout.mockResolvedValue([]);
    remove();
    await waitFor(() => expect(links()[0]).toBe("http://10.0.0.2:3030"));
  });

  it("says when a change failed", async () => {
    fireEvent.change(await open(), { target: { value: "l1" } });
    dialogs.confirmDialog.mockResolvedValue(true);
    api.deleteRemoteLayout.mockRejectedValue(new Error("disk"));
    fireEvent.click(screen.getByRole("button", { name: "remoteAccess.layouts.delete" }));
    expect((await screen.findByRole("alert")).textContent).toBe("remoteAccess.layouts.failed");
  });

  it("shows at once the ones saved from a remote", async () => {
    await open();
    act(() => push([layout("l1", "Bajista"), layout("l2", "Teclas")]));
    expect(screen.getByRole("option", { name: "Teclas" })).toBeTruthy();
  });
});
