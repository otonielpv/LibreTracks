import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key.split(".").pop() }),
}));

const api = vi.hoisted(() => ({
  setSongJunction: vi.fn(async () => ({ projectRevision: 2 })),
}));
vi.mock("../desktopApi", () => api);

import { SetlistJunctionMenu } from "./SetlistJunctionMenu";

const region = (
  id: string,
  start: number,
  end: number,
  extra: Partial<SongRegionSummary> = {},
): SongRegionSummary =>
  ({ id, name: id.toUpperCase(), startSeconds: start, endSeconds: end, flowsIntoNext: false, ...extra }) as SongRegionSummary;

const anchor = () => {
  const button = document.createElement("button");
  document.body.appendChild(button);
  return { current: button };
};

describe("menú de una unión del Setlist", () => {
  it("Crossfade en dos canciones sueltas monta la entrante con el valor global", async () => {
    const applied = vi.fn();
    render(
      <SetlistJunctionMenu
        regions={[region("a", 0, 40), region("b", 40, 80)]}
        incomingId="b"
        anchorRef={anchor()}
        defaultSeconds={6}
        onSnapshotApplied={applied}
        onClose={() => {}}
        stopOptions={<span>global</span>}
      />,
    );
    expect(screen.getByRole("menuitemradio", { name: /stop/ }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText("global")).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitemradio", { name: /crossfade/ }));
    await waitFor(() => expect(applied).toHaveBeenCalled());
    expect(api.setSongJunction).toHaveBeenCalledWith("b", "crossfade", 6);
  });

  it("con crossfade enseña los segundos y + lo alarga medio segundo", async () => {
    render(
      <SetlistJunctionMenu
        regions={[
          region("a", 0, 40, { medley: "M", flowsIntoNext: true }),
          region("b", 36, 76, { medley: "M", crossfadeSeconds: 4 }),
        ]}
        incomingId="b"
        anchorRef={anchor()}
        defaultSeconds={0}
        onSnapshotApplied={() => {}}
        onClose={() => {}}
      />,
    );
    expect(screen.getByText("4 s", { selector: "output" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "more" }));
    await waitFor(() => expect(api.setSongJunction).toHaveBeenLastCalledWith("b", "crossfade", 4.5));
  });
});
