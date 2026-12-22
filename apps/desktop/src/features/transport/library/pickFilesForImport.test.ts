// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ ios: true, pickFilesForImportIos: vi.fn() }));
vi.mock("@libretracks/shared/desktopApi", () => ({
  get isIOSApp() {
    return api.ios;
  },
  pickFilesForImportIos: api.pickFilesForImportIos,
}));

import { pickFilesForImport } from "./mobileFilePicker";

describe("pickFilesForImport", () => {
  beforeEach(() => {
    document.body.replaceChildren();
    api.pickFilesForImportIos.mockReset();
  });

  it("iOS opens the Files app, never the WebView menu with the camera", async () => {
    api.ios = true;
    api.pickFilesForImportIos.mockResolvedValue([{ name: "C.wav", path: "/tmp/C.wav" }]);
    const files = await pickFilesForImport(false);
    expect(api.pickFilesForImportIos).toHaveBeenCalledWith(false);
    expect(files.map((file) => file.name)).toEqual(["C.wav"]);
    expect(await files[0].stage(true)).toBe("/tmp/C.wav");
    expect(document.querySelector('input[type="file"]')).toBeNull();
  });

  it("Android keeps the WebView chooser", async () => {
    api.ios = false;
    vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => {});
    const pending = pickFilesForImport(true);
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    expect(input.multiple).toBe(true);
    input.dispatchEvent(new Event("cancel"));
    expect(await pending).toEqual([]);
    expect(api.pickFilesForImportIos).not.toHaveBeenCalled();
  });
});
