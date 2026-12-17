// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import "../../../../shared/i18n";

const api = vi.hoisted(() => ({
  communityList: vi.fn(),
  communityGet: vi.fn(),
  communityInstall: vi.fn(),
  communityUpload: vi.fn(),
  communityUploads: vi.fn(),
  communityReport: vi.fn(),
  applyCuePack: vi.fn(),
  listCueLibrary: vi.fn(),
}));

vi.mock("../../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../desktopApi")>()),
  ...api,
}));
vi.mock("../../../telemetry/telemetry", () => ({ communityDeviceToken: async () => "a".repeat(64) }));

import { resetCueLibraryStore, useCueLibraryStore } from "../cueLibraryStore";
import { CommunityBrowser } from "./CommunityBrowser";
import { createCommunityHandlers } from "./communityHandlers";
import { resetCommunityStore, useCommunityStore } from "./communityStore";
import { ShareCuePackDialog } from "./ShareCuePackDialog";

const info = {
  id: "11111111-aaaa-4bbb-8ccc-000000000001",
  name: "Luces coro",
  description: "Para el coro",
  author: "Eri",
  license: "CC0" as const,
  tags: ["luces"],
  lang: "es",
  formatVersion: 1,
  cueCount: 2,
  ruleCount: 1,
  bytes: 900,
  createdAt: 1,
};

function setup() {
  const reloadLibrary = vi.fn();
  const handlers = createCommunityHandlers({
    reloadLibrary,
    setStatus: (message) => useCommunityStore.getState().set({ message }),
    translate: (key) => key,
    token: async () => "a".repeat(64),
  });
  render(
    <>
      <CommunityBrowser handlers={handlers} />
      <ShareCuePackDialog handlers={handlers} />
    </>,
  );
  return { handlers, reloadLibrary };
}

describe("community cue library", () => {
  beforeEach(() => {
    resetCommunityStore();
    resetCueLibraryStore();
    Object.values(api).forEach((mock) => mock.mockReset());
    api.communityList.mockResolvedValue({ packs: [info], hasMore: false });
    api.communityUploads.mockResolvedValue([]);
    api.communityGet.mockResolvedValue({
      pack: { id: "x", name: "Luces coro", items: [], rules: [], scenes: [] },
      summary: { cueCount: 2, ruleCount: 1, midiCues: 1, automationCues: 1, actionTypes: ["setTrackMute"] },
    });
  });
  afterEach(cleanup);

  it("the first-time notice shows once and the community warning is always there", async () => {
    setup();
    act(() => useCommunityStore.getState().set({ browserOpen: true }));
    expect(screen.getByText(/Antes de explorar|Before you browse/)).toBeTruthy();
    expect(api.communityList).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /Entendido|Got it/ }));
    await waitFor(() => expect(api.communityList).toHaveBeenCalled());
    expect(screen.getByRole("note").textContent).toMatch(/sin verificar|unverified/);
    // Cerrar y reabrir: sin aviso previo, con la banda.
    act(() => useCommunityStore.getState().set({ browserOpen: false }));
    act(() => useCommunityStore.getState().set({ browserOpen: true }));
    expect(screen.queryByText(/Antes de explorar|Before you browse/)).toBeNull();
    expect(screen.getByRole("note")).toBeTruthy();
  });

  it("installing saves to the library and never applies a pack to a song", async () => {
    const { reloadLibrary } = setup();
    useCommunityStore.getState().acceptNotice();
    act(() => useCommunityStore.getState().set({ browserOpen: true }));
    fireEvent.click(await screen.findByText("Luces coro"));
    const install = await screen.findByRole("button", { name: /Instalar|Install/ });
    await waitFor(() => expect((install as HTMLButtonElement).disabled).toBe(false));
    expect(screen.getByText(/setTrackMute/)).toBeTruthy();
    api.communityInstall.mockResolvedValue({});
    fireEvent.click(install);
    await waitFor(() => expect(api.communityInstall).toHaveBeenCalledWith(info.id));
    await waitFor(() => expect(reloadLibrary).toHaveBeenCalled());
    expect(api.applyCuePack).not.toHaveBeenCalled();
  });

  it("offline shows a translated message and does not throw", async () => {
    api.communityList.mockRejectedValue("community:offline:error sending request");
    setup();
    useCommunityStore.getState().acceptNotice();
    act(() => useCommunityStore.getState().set({ browserOpen: true }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/Sin conexión|Cannot reach/);
  });

  it("a rejected upload shows the reason; a good one is recorded", async () => {
    useCueLibraryStore.getState().setData({
      items: [],
      packs: [{ id: "pack-1", name: "Mi pack", items: [], rules: [], scenes: [], format: "libretracks-cues", version: 1 }] as never,
    });
    setup();
    act(() => useCommunityStore.getState().set({ shareTarget: "pack-1" }));
    fireEvent.change(screen.getAllByRole("textbox")[2], { target: { value: "Eri" } });
    api.communityUpload.mockRejectedValueOnce("community:blocked_word:bad");
    fireEvent.click(screen.getByRole("button", { name: /Publicar|Publish/ }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/palabra|word/);
    api.communityUpload.mockResolvedValueOnce({ remoteId: "22222222-aaaa-4bbb-8ccc-000000000002", name: "Mi pack", status: "published", uploadedAt: 1 });
    // El aviso sale antes de que el botón vuelva a estar libre: hay que esperar
    // a que se habilite o, en un equipo lento, el segundo clic se pierde.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: /Publicar|Publish/ }) as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(screen.getByRole("button", { name: /Publicar|Publish/ }));
    await waitFor(() => expect(useCommunityStore.getState().uploads).toHaveLength(1));
    expect(useCommunityStore.getState().shareTarget).toBeNull();
    const [packId, meta] = api.communityUpload.mock.calls[1];
    expect(packId).toBe("pack-1");
    expect(meta.license).toBe("CC-BY-4.0");
  });
});
