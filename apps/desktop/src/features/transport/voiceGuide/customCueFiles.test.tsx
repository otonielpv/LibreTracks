import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  isMobileApp: true,
  listCustomVoiceCues: vi.fn(),
  openCustomCuesFolder: vi.fn(),
  pickFilesForImport: vi.fn(),
  importCustomVoiceCues: vi.fn(),
  deleteCustomVoiceCue: vi.fn(),
  renameCustomVoiceCue: vi.fn(),
  previewCustomVoiceCue: vi.fn(),
}));
vi.mock("../desktopApi", async (original) => ({
  ...(await original<typeof import("../desktopApi")>()),
  ...api,
}));
const dialogs = vi.hoisted(() => ({
  confirmDialog: vi.fn(),
  alertDialog: vi.fn(),
  promptDialog: vi.fn(),
}));
vi.mock("../../../shared/dialog/dialogService", () => dialogs);

import { DEFAULT_APP_SETTINGS } from "@libretracks/shared/models";
import i18n from "../../../shared/i18n";
import { VoiceGuideControls, VoiceGuidePopover } from "../panels/VoiceGuidePopover";
import { CustomCuesModal } from "./CustomCuesModal";
import { useCustomCuesStore } from "./customCuesStore";
import { pickCustomCue, rememberCustomCue, useCustomCueWindowStore } from "./customCueWindowStore";

const t = i18n.t.bind(i18n);
const text = (key: string, name?: string) => t(`transport.customCues.${key}`, { name });
const cue = { name: "todos_arriba", label: "Todos arriba", removable: true };
const fromPack = { name: "del_pack", label: "Del pack", removable: false };
const many = ["Canción", "Dos", "Tres", "Cuatro", "Cinco", "Seis"].map((label) => ({
  name: label.toLowerCase(),
  label,
  removable: true,
}));

function showPanel() {
  render(
    <>
      <VoiceGuideControls
        settings={{ ...DEFAULT_APP_SETTINGS, voiceGuideEnabled: true }}
        routeOptions={[]}
        onChange={vi.fn()}
        onVolumeDraftChange={vi.fn()}
        onCommitVolume={vi.fn()}
      />
      <CustomCuesModal />
    </>,
  );
}

async function showManager(cues: object[]) {
  api.listCustomVoiceCues.mockResolvedValue(cues);
  showPanel();
  fireEvent.click(screen.getByText(text("manage")));
  return within(await screen.findByRole("dialog"));
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useCustomCuesStore.setState({ cues: [], loaded: false });
  useCustomCueWindowStore.getState().close();
  api.listCustomVoiceCues.mockResolvedValue([]);
  api.previewCustomVoiceCue.mockResolvedValue(60);
  dialogs.confirmDialog.mockResolvedValue(true);
});

describe("gestionar los anuncios personalizados", () => {
  it("el panel de la guía solo dice cuántos hay, aunque haya muchos", async () => {
    api.listCustomVoiceCues.mockResolvedValue(many);
    showPanel();
    expect(await screen.findByText(t("transport.customCues.count", { count: 6 }))).toBeTruthy();
    expect(screen.queryByText("Canción")).toBeNull();
  });

  it("abrir la ventana cierra el panel, que si no la taparía", async () => {
    const onClose = vi.fn();
    render(
      <VoiceGuidePopover
        open
        anchorRef={{ current: document.createElement("button") }}
        settings={{ ...DEFAULT_APP_SETTINGS, voiceGuideEnabled: true }}
        routeOptions={[]}
        onClose={onClose}
        onChange={vi.fn()}
        onVolumeDraftChange={vi.fn()}
        onCommitVolume={vi.fn()}
      />,
    );
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText(text("manage")));
    expect(onClose).toHaveBeenCalled();
  });

  it("añadir abre el selector del sistema y lo elegido aparece en la lista", async () => {
    const files = [{ name: "todos_arriba.m4a", path: "/cache/0/todos_arriba.m4a" }];
    api.pickFilesForImport.mockResolvedValue(files);
    const dialog = await showManager([]);
    await waitFor(() => expect(api.listCustomVoiceCues).toHaveBeenCalled());
    api.listCustomVoiceCues.mockResolvedValue([cue]);
    fireEvent.click(dialog.getByText(text("addAudio")));
    expect(await dialog.findByText("Todos arriba")).toBeTruthy();
    expect(api.importCustomVoiceCues).toHaveBeenCalledWith(files);
  });

  it("un archivo que no vale se cuenta en vez de no hacer nada", async () => {
    api.pickFilesForImport.mockResolvedValue([{ name: "x.wav", path: "/cache/0/x.wav" }]);
    api.importCustomVoiceCues.mockRejectedValueOnce("probe x.wav: unsupported");
    showPanel();
    fireEvent.click(screen.getByText(text("addAudio")));
    await waitFor(() => expect(dialogs.alertDialog).toHaveBeenCalledOnce());
  });

  it("solo se borran los del usuario, y solo si lo confirma", async () => {
    const dialog = await showManager([cue, fromPack]);
    const remove = await dialog.findByLabelText(text("delete", cue.label));
    expect(dialog.queryByLabelText(text("delete", fromPack.label))).toBeNull();
    dialogs.confirmDialog.mockResolvedValueOnce(false);
    fireEvent.click(remove);
    await waitFor(() => expect(dialogs.confirmDialog).toHaveBeenCalledOnce());
    expect(api.deleteCustomVoiceCue).not.toHaveBeenCalled();
    fireEvent.click(remove);
    await waitFor(() => expect(api.deleteCustomVoiceCue).toHaveBeenCalledWith("todos_arriba"));
  });

  it("renombrar cambia el nombre de la lista y no el del archivo", async () => {
    const dialog = await showManager([cue]);
    dialogs.promptDialog.mockResolvedValueOnce(null).mockResolvedValueOnce(" Brazos ");
    const rename = await dialog.findByLabelText(text("rename", cue.label));
    fireEvent.click(rename);
    await waitFor(() => expect(dialogs.promptDialog).toHaveBeenCalledOnce());
    expect(api.renameCustomVoiceCue).not.toHaveBeenCalled();
    fireEvent.click(rename);
    await waitFor(() =>
      expect(api.renameCustomVoiceCue).toHaveBeenCalledWith("todos_arriba", "Brazos"),
    );
  });

  it("se escucha uno cada vez, y cerrar lo para", async () => {
    const dialog = await showManager([cue, fromPack]);
    fireEvent.click(await dialog.findByLabelText(text("listen", cue.label)));
    await dialog.findByLabelText(text("stop", cue.label));
    fireEvent.click(dialog.getByLabelText(text("listen", fromPack.label)));
    await dialog.findByLabelText(text("stop", fromPack.label));
    expect(dialog.getByLabelText(text("listen", cue.label))).toBeTruthy();
    act(() => useCustomCueWindowStore.getState().close());
    expect(api.previewCustomVoiceCue.mock.calls).toEqual([["todos_arriba"], ["del_pack"], [null]]);
  });

  it("al acabar el audio el botón vuelve a ser el de escuchar", async () => {
    api.previewCustomVoiceCue.mockResolvedValue(0.01);
    const dialog = await showManager([cue]);
    fireEvent.click(await dialog.findByLabelText(text("listen", cue.label)));
    await dialog.findByLabelText(text("listen", cue.label));
    expect(api.previewCustomVoiceCue).toHaveBeenCalledOnce();
  });
});

describe("elegir un anuncio para una marca", () => {
  it("busca sin tildes, y lo elegido sale luego en recientes", async () => {
    api.listCustomVoiceCues.mockResolvedValue(many);
    render(<CustomCuesModal />);
    const onPick = vi.fn();
    act(() => pickCustomCue(onPick));
    await screen.findByText("Dos");
    expect(screen.queryByText(text("recent"))).toBeNull();
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "cancion" } });
    expect(screen.queryByText("Dos")).toBeNull();
    fireEvent.click(screen.getByText("Canción"));
    expect(onPick).toHaveBeenCalledWith(many[0]);
    expect(screen.queryByRole("dialog")).toBeNull();

    act(() => pickCustomCue(onPick));
    const recent = await screen.findByRole("list", { name: text("recent") });
    expect(within(recent).getByText("Canción")).toBeTruthy();
  });

  it("un reciente cuyo archivo ya no está no sale", async () => {
    rememberCustomCue("borrado");
    api.listCustomVoiceCues.mockResolvedValue(many);
    render(<CustomCuesModal />);
    act(() => pickCustomCue(vi.fn()));
    await screen.findByText("Dos");
    expect(screen.queryByText(text("recent"))).toBeNull();
  });
});
