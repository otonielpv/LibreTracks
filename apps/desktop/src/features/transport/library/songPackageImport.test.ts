import { afterEach, describe, expect, it, vi } from "vitest";
import type { SongView } from "@libretracks/shared/models";

import { useSongStore } from "../songStore";

const api = vi.hoisted(() => ({
  pickExternalProjectPath: vi.fn(),
  importExternalProjectFromPathWithProgress: vi.fn(),
  createSongNamed: vi.fn(),
}));
const alertDialog = vi.hoisted(() => vi.fn(() => Promise.resolve(true)));
vi.mock("../desktopApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../desktopApi")>()),
  ...api,
  isAndroidApp: true,
}));
vi.mock("../../../shared/dialog/dialogService", () => ({ alertDialog }));

import { createSongPackageImport, landedAtSeconds } from "./songPackageImport";

function songWithRegions(regions: Array<{ id: string; startSeconds: number }>): SongView {
  return { regions } as unknown as SongView;
}

describe("landedAtSeconds", () => {
  afterEach(() => {
    useSongStore.setState({ song: null });
  });

  it("reports where the new song landed, not where it was asked for", () => {
    // Asked for 0:05, inside the first song: the backend moved it to the end.
    useSongStore.setState({
      song: songWithRegions([
        { id: "first", startSeconds: 0 },
        { id: "imported", startSeconds: 248 },
      ]),
    });
    expect(landedAtSeconds(new Set(["first"]), 5)).toBe(248);
  });

  it("takes the earliest region when an import adds several", () => {
    useSongStore.setState({
      song: songWithRegions([
        { id: "a", startSeconds: 0 },
        { id: "b", startSeconds: 300 },
        { id: "c", startSeconds: 200 },
      ]),
    });
    expect(landedAtSeconds(new Set(["a"]), 0)).toBe(200);
  });

  it("falls back to the requested position when nothing new is found", () => {
    useSongStore.setState({ song: songWithRegions([{ id: "a", startSeconds: 0 }]) });
    expect(landedAtSeconds(new Set(["a"]), 42)).toBe(42);
    useSongStore.setState({ song: null });
    expect(landedAtSeconds(new Set(), 7)).toBe(7);
  });
});

describe("picking an Ableton/Reaper project on a phone", () => {
  function setup() {
    const deps = {
      t: (key: string) => key,
      setPackageUnpackUiState: vi.fn(),
      applyPlaybackSnapshot: vi.fn(),
      refreshLibraryState: vi.fn(async () => []),
      mergeLibraryAssets: vi.fn(),
      refreshSongView: vi.fn(async () => null),
      setStatus: vi.fn(),
      formatErrorStatus: (error: unknown) => String(error),
    };
    return {
      deps,
      ...createSongPackageImport(
        () => deps as unknown as ReturnType<Parameters<typeof createSongPackageImport>[0]>,
      ),
    };
  }

  afterEach(() => {
    vi.clearAllMocks();
  });

  it("becomes a session of its own, named after the project", async () => {
    api.pickExternalProjectPath.mockResolvedValue("picked-project:/Set/Mi Cancion.als");
    api.createSongNamed.mockResolvedValue({ songFilePath: null });
    api.importExternalProjectFromPathWithProgress.mockResolvedValue({});
    await setup().pickAndImportExternalProject(true);
    expect(api.createSongNamed).toHaveBeenCalledWith("Mi Cancion", undefined);
    expect(api.importExternalProjectFromPathWithProgress).toHaveBeenCalledWith(
      "picked-project:/Set/Mi Cancion.als",
      0,
    );
    expect(alertDialog).not.toHaveBeenCalled();
  });

  it("says why when the folder holds no project, and creates nothing", async () => {
    api.pickExternalProjectPath.mockRejectedValue("no project");
    await setup().pickAndImportExternalProject(true);
    expect(alertDialog).toHaveBeenCalledWith("no project");
    expect(api.createSongNamed).not.toHaveBeenCalled();
  });

  it("says why when the import itself fails", async () => {
    api.pickExternalProjectPath.mockResolvedValue("picked-project:/a.rpp");
    api.importExternalProjectFromPathWithProgress.mockRejectedValue("no audio");
    const { deps, pickAndImportExternalProject } = setup();
    await pickAndImportExternalProject();
    expect(alertDialog).toHaveBeenCalledWith("no audio");
    expect(deps.setPackageUnpackUiState).toHaveBeenLastCalledWith({ active: false, percent: 0 });
  });
});
