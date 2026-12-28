import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { SongRegionSummary } from "@libretracks/shared/models";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key.split(".").pop() }),
}));

const api = vi.hoisted(() => ({
  setSongJunction: vi.fn(async () => ({ projectRevision: 2 })),
  setSongCrossfadeShape: vi.fn(async () => ({ projectRevision: 3 })),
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

  const crossfaded = (extra: Partial<SongRegionSummary> = {}) => [
    region("a", 0, 40, { medley: "M", flowsIntoNext: true }),
    region("b", 36, 76, { medley: "M", crossfadeSeconds: 4, ...extra }),
  ];
  const mount = (regions: SongRegionSummary[]) =>
    render(
      <SetlistJunctionMenu
        regions={regions}
        incomingId="b"
        anchorRef={anchor()}
        defaultSeconds={0}
        onSnapshotApplied={() => {}}
        onClose={() => {}}
      />,
    );

  it("con crossfade salen la curva y el cruce; Lineal llama al comando con el cruce actual", async () => {
    mount(crossfaded());
    expect(screen.getByRole("radiogroup", { name: "curve" })).toBeTruthy();
    expect(screen.getByRole("radiogroup", { name: "crossing" })).toBeTruthy();
    expect(screen.getByRole("radio", { name: "curveEqualPower" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("radio", { name: "crossingCentre" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("radio", { name: "curveLinear" }));
    await waitFor(() => expect(api.setSongCrossfadeShape).toHaveBeenLastCalledWith("b", "linear", 0.5));
    // Clicks are ignored while the first change is still being applied.
    await waitFor(() => expect(document.querySelector(".lt-setlist-junction-menu")?.getAttribute("aria-busy")).toBe("false"));
    fireEvent.click(screen.getByRole("radio", { name: "crossingEarly" }));
    await waitFor(() => expect(api.setSongCrossfadeShape).toHaveBeenLastCalledWith("b", "equalPower", 0.35));
  });

  it("marca la forma actual y enseña el porcentaje si el cruce no es un preset", () => {
    mount(crossfaded({ crossfadeShape: { curve: "sCurve", crossing: 0.42 } }));
    expect(screen.getByRole("radio", { name: "curveSCurve" }).getAttribute("aria-checked")).toBe("true");
    for (const name of ["crossingEarly", "crossingCentre", "crossingLate"]) {
      expect(screen.getByRole("radio", { name }).getAttribute("aria-checked")).toBe("false");
    }
    expect(screen.getByText(/42 %/)).toBeTruthy();
  });

  it("en modo Parar no salen la curva ni el cruce", () => {
    mount([region("a", 0, 40), region("b", 44, 84)]);
    expect(screen.queryByRole("radiogroup", { name: "curve" })).toBeNull();
  });
});
