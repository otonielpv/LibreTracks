import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  exportReferencePackage: vi.fn(async () => true),
  exportReferenceSession: vi.fn(async () => true),
  cancelRenderSongAudio: vi.fn(async () => undefined),
  listenToSessionExportProgress: vi.fn(async () => () => undefined),
}));
vi.mock("../desktopApi", () => api);
vi.mock("../mobile/backNavigation", () => ({ useDismissOnBack: () => undefined }));

import { ReferenceExportDialog } from "./ReferenceExportDialog";
import { useReferenceExportStore } from "./referenceExportStore";

describe("ReferenceExportDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useReferenceExportStore.setState({ target: null });
  });

  it("renders nothing until a target is opened", () => {
    const { container } = render(<ReferenceExportDialog />);
    expect(container.innerHTML).toBe("");
  });

  it("exports a song with the click option and closes", async () => {
    render(<ReferenceExportDialog />);
    act(() => useReferenceExportStore.getState().open({ kind: "song", regionId: "r1", regionName: "Song" }));
    fireEvent.click(screen.getByRole("checkbox"));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /export|exportar/i }));
    });
    expect(api.exportReferencePackage).toHaveBeenCalledWith("r1", true);
    expect(useReferenceExportStore.getState().target).toBeNull();
  });

  it("exports the session without the click by default", async () => {
    render(<ReferenceExportDialog />);
    act(() => useReferenceExportStore.getState().open({ kind: "session" }));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /export|exportar/i }));
    });
    expect(api.exportReferenceSession).toHaveBeenCalledWith(false);
  });

  it("shows the backend error and stays open", async () => {
    api.exportReferenceSession.mockRejectedValueOnce(new Error("sin espacio"));
    render(<ReferenceExportDialog />);
    act(() => useReferenceExportStore.getState().open({ kind: "session" }));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /export|exportar/i }));
    });
    expect(screen.getByRole("alert").textContent).toContain("sin espacio");
    expect(useReferenceExportStore.getState().target).not.toBeNull();
  });
});
