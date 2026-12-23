import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { pickDriveFiles } from "../desktopApi";
import { AddFromDrive } from "./AddFromDrive";
import { useCloudStore } from "./cloudStore";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: object) => `${key} ${JSON.stringify(values ?? {})}`,
  }),
}));
vi.mock("../../telemetry/telemetry", () => ({ recordProductEvent: vi.fn() }));
vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  isMobileApp: false,
  pickDriveFiles: vi.fn(),
}));

describe("añadir archivos de mi Drive", () => {
  beforeEach(() => useCloudStore.getState().reset());

  it("dice cuantos se han añadido y cuales estan en otra carpeta, y recarga la lista", async () => {
    vi.mocked(pickDriveFiles).mockResolvedValue({
      added: ["a.ltpkg", "b.ltpkg"],
      elsewhere: ["c.ltpkg"],
      notPackages: [],
    });
    const onAdded = vi.fn();
    render(<AddFromDrive onAdded={onAdded} />);
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(onAdded).toHaveBeenCalledTimes(1));
    const status = screen.getByRole("status").textContent;
    expect(status).toContain('addFromDrive.added {"count":2}');
    expect(status).toContain("c.ltpkg");
    expect(status).not.toContain("notPackages");
  });

  it("cerrar la ventana de Google no es un error; un fallo si", async () => {
    render(<AddFromDrive onAdded={vi.fn()} />);
    vi.mocked(pickDriveFiles).mockRejectedValue("the transfer was cancelled");
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(screen.getByRole("button")).toHaveProperty("disabled", false));
    expect(useCloudStore.getState().error).toBeNull();
    vi.mocked(pickDriveFiles).mockRejectedValue("the sign-in timed out");
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(useCloudStore.getState().error).toBe("the sign-in timed out"));
  });
});
