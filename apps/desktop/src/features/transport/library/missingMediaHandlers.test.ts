import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  mobile: false,
  importStagedAudioFiles: vi.fn(),
  pickFilesForImport: vi.fn(),
  resolveMissingFile: vi.fn(async () => ({})),
}));
const open = vi.hoisted(() => vi.fn());
const alertDialog = vi.hoisted(() => vi.fn());

vi.mock("../../../shared/dialog/dialogService", () => ({ alertDialog }));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open }));
vi.mock("@libretracks/shared/desktopApi", () => ({
  get isMobileApp() {
    return api.mobile;
  },
  importStagedAudioFiles: api.importStagedAudioFiles,
  pickFilesForImport: api.pickFilesForImport,
  resolveMissingFile: api.resolveMissingFile,
  pickLibraryPlace: vi.fn(),
  relinkMissingFromFolder: vi.fn(),
  removeMissingFile: vi.fn(),
}));

import { createMissingMediaHandlers } from "./missingMediaHandlers";

const handlers = createMissingMediaHandlers({
  runAction: (action) => action(),
  applyPlaybackSnapshot: vi.fn(),
  refreshSongView: vi.fn(async () => undefined),
  refreshLibraryState: vi.fn(async () => undefined),
  setStatus: vi.fn(),
  savedMessage: () => "saved",
  removedMessage: () => "removed",
  skippedMessage: (skipped) => `unreadable: ${skipped[0].fileName}`,
  locateTitle: () => "title",
  filterName: (isVideo) => (isVideo ? "Video" : "Audio"),
});

describe("locateMissingFile", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.mobile = false;
  });

  it.each([
    ["C:/x/bass.wav", "Audio", "wav", "mp4"],
    ["C:/x/intro.mp4", "Video", "mp4", "wav"],
  ])("desktop filters the dialog by what is missing: %s", async (missing, name, shown, hidden) => {
    open.mockResolvedValue("D:/new");
    await handlers.locateMissingFile(missing);
    const [options] = open.mock.calls[0];
    expect(options.title).toBe("title");
    expect(options.filters[0].name).toBe(name);
    expect(options.filters[0].extensions).toContain(shown);
    expect(options.filters[0].extensions).not.toContain(hidden);
    expect(api.resolveMissingFile).toHaveBeenCalledWith(missing, "D:/new");
  });

  it("mobile brings the picked copy into the session and relinks to it", async () => {
    api.mobile = true;
    api.pickFilesForImport.mockResolvedValue([{ name: "bass.wav", path: "/cache/bass.wav" }]);
    api.importStagedAudioFiles.mockResolvedValue({ assets: [{ filePath: "audio/bass.wav" }] });
    await handlers.locateMissingFile("old/bass.wav");
    expect(api.pickFilesForImport).toHaveBeenCalledWith(false, true);
    expect(api.importStagedAudioFiles).toHaveBeenCalledWith([
      { fileName: "bass.wav", sourcePath: "/cache/bass.wav" },
    ]);
    expect(api.resolveMissingFile).toHaveBeenCalledWith("old/bass.wav", "audio/bass.wav");
  });

  it("mobile: a file that is not audio is reported, not ignored", async () => {
    api.mobile = true;
    api.pickFilesForImport.mockResolvedValue([{ name: "notes.txt", path: "/cache/notes.txt" }]);
    api.importStagedAudioFiles.mockResolvedValue({ assets: [], skipped: [{ fileName: "notes.txt" }] });
    await handlers.locateMissingFile("old/bass.wav");
    expect(alertDialog).toHaveBeenCalledWith("unreadable: notes.txt");
    expect(api.resolveMissingFile).not.toHaveBeenCalled();
  });

  it("mobile: cancelling changes nothing", async () => {
    api.mobile = true;
    api.pickFilesForImport.mockResolvedValue([]);
    await handlers.locateMissingFile("old/bass.wav");
    expect(api.resolveMissingFile).not.toHaveBeenCalled();
  });
});
