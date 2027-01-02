import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  isMobileApp: true,
  listCustomVoiceCues: vi.fn(),
  openCustomCuesFolder: vi.fn(),
  pickFilesForImport: vi.fn(),
  importCustomVoiceCues: vi.fn(),
  deleteCustomVoiceCue: vi.fn(),
}));
vi.mock("../desktopApi", async (original) => ({
  ...(await original<typeof import("../desktopApi")>()),
  ...api,
}));
const dialogs = vi.hoisted(() => ({ confirmDialog: vi.fn(), alertDialog: vi.fn() }));
vi.mock("../../../shared/dialog/dialogService", () => dialogs);

import { DEFAULT_APP_SETTINGS } from "@libretracks/shared/models";
import i18n from "../../../shared/i18n";
import { VoiceGuideControls } from "../panels/VoiceGuidePopover";
import { useCustomCuesStore } from "./customCuesStore";

const t = i18n.t.bind(i18n);
const cue = { name: "todos_arriba", label: "Todos arriba", removable: true };
const fromPack = { name: "del_pack", label: "Del pack", removable: false };

function show() {
  render(
    <VoiceGuideControls
      settings={{ ...DEFAULT_APP_SETTINGS, voiceGuideEnabled: true }}
      routeOptions={[]}
      onChange={vi.fn()}
      onVolumeDraftChange={vi.fn()}
      onCommitVolume={vi.fn()}
    />,
  );
}

describe("anuncios personalizados en móvil", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useCustomCuesStore.setState({ cues: [], loaded: false });
    api.listCustomVoiceCues.mockResolvedValue([]);
    dialogs.confirmDialog.mockResolvedValue(true);
  });

  it("el botón abre el selector y lo elegido aparece en la lista", async () => {
    const files = [{ name: "todos_arriba.m4a", path: "/cache/0/todos_arriba.m4a" }];
    api.pickFilesForImport.mockResolvedValue(files);
    show();
    expect(screen.queryByText(t("transport.customCues.openFolder"))).toBeNull();
    await waitFor(() => expect(api.listCustomVoiceCues).toHaveBeenCalled());
    api.listCustomVoiceCues.mockResolvedValue([cue]);
    fireEvent.click(screen.getByText(t("transport.customCues.addAudio")));
    expect(await screen.findByText("Todos arriba")).toBeTruthy();
    expect(api.importCustomVoiceCues).toHaveBeenCalledWith(files);
    expect(api.openCustomCuesFolder).not.toHaveBeenCalled();
  });

  it("un archivo que no vale se cuenta en vez de no hacer nada", async () => {
    api.pickFilesForImport.mockResolvedValue([{ name: "x.wav", path: "/cache/0/x.wav" }]);
    api.importCustomVoiceCues.mockRejectedValueOnce("probe x.wav: unsupported");
    show();
    fireEvent.click(screen.getByText(t("transport.customCues.addAudio")));
    await waitFor(() => expect(dialogs.alertDialog).toHaveBeenCalledOnce());
  });

  it("solo se borran los del usuario, y solo si lo confirma", async () => {
    api.listCustomVoiceCues.mockResolvedValue([cue, fromPack]);
    show();
    const remove = await screen.findByLabelText(
      t("transport.customCues.delete", { name: cue.label }),
    );
    expect(screen.queryByText("Del pack")).toBeNull();
    dialogs.confirmDialog.mockResolvedValueOnce(false);
    fireEvent.click(remove);
    await waitFor(() => expect(dialogs.confirmDialog).toHaveBeenCalledOnce());
    expect(api.deleteCustomVoiceCue).not.toHaveBeenCalled();
    fireEvent.click(remove);
    await waitFor(() => expect(api.deleteCustomVoiceCue).toHaveBeenCalledWith("todos_arriba"));
  });
});
