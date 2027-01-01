// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AudioDeviceDescriptor } from "@libretracks/shared/models";
import { AudioDriverPanelField } from "./AudioDriverPanelField";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const devices = [
  { backend: "wasapi", stableId: "Windows Audio::Speakers", name: "Speakers" },
  { backend: "asio", stableId: "ASIO::ASIO4ALL v2", name: "ASIO4ALL v2" },
] as AudioDeviceDescriptor[];

describe("AudioDriverPanelField", () => {
  afterEach(cleanup);

  it("only shows for an ASIO device", () => {
    const onOpen = vi.fn(async () => {});
    const { container, rerender } = render(
      <AudioDriverPanelField devices={devices} selectedId="" onOpen={onOpen} />,
    );
    expect(container.firstChild).toBeNull();
    rerender(<AudioDriverPanelField devices={devices} selectedId={devices[0].stableId} onOpen={onOpen} />);
    expect(container.firstChild).toBeNull();
    rerender(<AudioDriverPanelField devices={devices} selectedId={devices[1].stableId} onOpen={onOpen} />);
    expect(screen.getByRole("button")).toBeTruthy();
  });

  it("stays disabled until the driver window is closed", async () => {
    let close = () => {};
    const onOpen = vi.fn(() => new Promise<void>((resolve) => (close = resolve)));
    render(<AudioDriverPanelField devices={devices} selectedId={devices[1].stableId} onOpen={onOpen} />);
    const button = screen.getByRole<HTMLButtonElement>("button");

    fireEvent.click(button);
    expect(onOpen).toHaveBeenCalledWith("ASIO4ALL v2");
    expect(button.disabled).toBe(true);
    expect(button.textContent).toBe("transport.settingsModal.audioDriverPanelOpen");

    close();
    await waitFor(() => expect(button.disabled).toBe(false));
  });
});
