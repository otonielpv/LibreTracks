import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  listUnusedLibraryAssets: vi.fn(async () => [{ filePath: "audio/sobra.wav", sizeBytes: 2 * 1024 * 1024 }]),
  deleteUnusedLibraryAssets: vi.fn(async () => ({ deleted: 1, freedBytes: 2 * 1024 * 1024 })),
}));

vi.mock("@libretracks/shared/desktopApi", async (original) => ({
  ...(await original<typeof import("@libretracks/shared/desktopApi")>()),
  ...api,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { SessionCleanupField } from "./SessionCleanupField";

describe("limpiar datos de la sesión", () => {
  it("pide confirmación y borra el audio sin usar", async () => {
    render(<SessionCleanupField />);
    fireEvent.click(await screen.findByText("transport.settingsModal.cleanupAction"));
    expect(screen.getByText(/audio\/sobra\.wav/)).toBeTruthy();
    fireEvent.click(screen.getByText("transport.settingsModal.cleanupConfirm"));
    await waitFor(() => expect(api.deleteUnusedLibraryAssets).toHaveBeenCalledWith(["audio/sobra.wav"]));
    expect(await screen.findByText("transport.settingsModal.cleanupDone")).toBeTruthy();
  });
});
