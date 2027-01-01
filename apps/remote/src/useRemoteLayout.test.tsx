import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { builtInLayout, type LayoutScreen } from "./builtInLayouts";
import { DEVICE_LAYOUT, sameDesign } from "./layoutLibrary";
import { useLayoutLibraryStore } from "./layoutLibraryStore";
import { LayoutPicker } from "./layoutPicker";
import { LayoutWelcome } from "./layoutWelcome";
import { defaultLayout, writeStoredLayout, type RemoteLayout } from "./remoteLayout";
import { useRemoteLayout } from "./useRemoteLayout";

const SCREEN: LayoutScreen = { profile: "phone", narrow: true, rows: 38 };
const send = vi.fn((_command: Record<string, unknown>) => true);

const mount = (screenSize = SCREEN) =>
  renderHook(({ size }) => useRemoteLayout(size, send), { initialProps: { size: screenSize } });

const receive = (layouts: { id: string; name: string; updatedAt: number; layout: unknown }[]) =>
  act(() => useLayoutLibraryStore.getState().receive({ layouts }));

const without = (layout: RemoteLayout, count: number): RemoteLayout => ({
  ...layout,
  tabs: layout.tabs.map((tab) => ({ ...tab, widgets: tab.widgets.slice(0, tab.widgets.length - count) })),
});

const stage = builtInLayout("builtin-stage", SCREEN);

describe("the layout on screen", () => {
  beforeEach(() => {
    window.localStorage.clear();
    window.sessionStorage.clear();
    window.history.replaceState(null, "", "/");
    useLayoutLibraryStore.setState({ layouts: null });
    send.mockClear();
    send.mockReturnValue(true);
  });
  afterEach(() => vi.useRealTimers());

  it("starts on the device's own layout, as always", () => {
    const { result } = mount();
    expect(result.current.source).toBe(DEVICE_LAYOUT);
    expect(window.location.search).toBe("");
  });

  it("opens the one in the address and remembers it", () => {
    window.history.replaceState(null, "", "/?layout=builtin-singer");
    expect(mount().result.current.source).toBe("builtin-singer");
    window.history.replaceState(null, "", "/");
    expect(mount().result.current.source).toBe("builtin-singer");
    expect(window.location.search).toBe("?layout=builtin-singer");
  });

  it("lays a built-in one out again when the device turns", () => {
    const { result, rerender } = mount();
    act(() => result.current.pick("builtin-stage"));
    rerender({ size: { ...SCREEN, narrow: false, rows: 20 } });
    expect(sameDesign(result.current.layout, stage)).toBe(false);
    expect(result.current.edited).toBe(false);
  });

  it("keeps edits of a shared one apart from the device's own", () => {
    const { result } = mount();
    const own = result.current.layout;
    act(() => result.current.pick("builtin-stage"));
    act(() => result.current.startEditing());
    act(() => result.current.update(without(result.current.layout, 1)));
    act(() => result.current.finishEditing());
    expect(result.current.edited).toBe(true);
    // Still there after closing the page.
    expect(sameDesign(mount().result.current.layout, without(stage, 1))).toBe(true);
    act(() => result.current.pick(DEVICE_LAYOUT));
    expect(sameDesign(result.current.layout, own)).toBe(true);
    act(() => result.current.pick("builtin-stage"));
    act(() => result.current.reset());
    expect(result.current.edited).toBe(false);
    expect(sameDesign(result.current.layout, stage)).toBe(true);
  });

  it("cancelling, or changing nothing, leaves no edits", () => {
    const { result } = mount();
    act(() => result.current.pick("builtin-stage"));
    act(() => result.current.startEditing());
    act(() => result.current.finishEditing());
    expect(result.current.edited).toBe(false);
    act(() => result.current.startEditing());
    act(() => result.current.update(without(result.current.layout, 2)));
    act(() => result.current.cancelEditing());
    expect(result.current.edited).toBe(false);
    expect(sameDesign(result.current.layout, stage)).toBe(true);
  });

  it("follows the changes saved from another device, but not over its own edits", () => {
    window.history.replaceState(null, "", "/?layout=l1");
    receive([{ id: "l1", name: "Bajista", updatedAt: 1, layout: stage }]);
    const { result } = mount();
    receive([{ id: "l1", name: "Bajista", updatedAt: 2, layout: without(stage, 1) }]);
    expect(sameDesign(result.current.layout, without(stage, 1))).toBe(true);

    act(() => result.current.startEditing());
    act(() => result.current.update(without(stage, 3)));
    receive([{ id: "l1", name: "Bajista", updatedAt: 3, layout: stage }]);
    expect(sameDesign(result.current.layout, without(stage, 3))).toBe(true);
    act(() => result.current.finishEditing());
    expect(result.current.edited).toBe(true);
  });

  it("keeps showing one that was deleted, also after reopening", () => {
    window.history.replaceState(null, "", "/?layout=l1");
    receive([{ id: "l1", name: "Bajista", updatedAt: 1, layout: stage }]);
    const { result } = mount();
    receive([]);
    expect(result.current.removed).toBe(true);
    expect(sameDesign(result.current.layout, stage)).toBe(true);
    const reopened = mount().result;
    expect(reopened.current.missing).toBe(false);
    expect(reopened.current.name).toBe("Bajista");
  });

  it("falls back to the device's own one when nobody knows the link", () => {
    window.history.replaceState(null, "", "/?layout=lnever");
    receive([]);
    const { result } = mount();
    expect(result.current.missing).toBe(true);
    expect(result.current.source).toBe(DEVICE_LAYOUT);
  });

  it("says a layout is saved only when LibreTracks sends it back", () => {
    vi.useFakeTimers();
    receive([]);
    const { result } = mount();
    act(() => result.current.saveAsNew("Mío"));
    const { id, layout } = send.mock.calls[0][0] as { id: string; layout: unknown };
    expect(result.current.saveState).toBe("saving");
    receive([{ id, name: "Mío", updatedAt: 5, layout }]);
    expect(result.current.saveState).toBe("saved");
    expect(result.current.source).toBe(id);

    act(() => result.current.saveChanges());
    act(() => void vi.advanceTimersByTime(7000));
    expect(result.current.saveState).toBe("failed");
    send.mockReturnValue(false);
    act(() => result.current.saveChanges());
    expect(result.current.saveState).toBe("failed");
  });
});

describe("layout picker", () => {
  beforeEach(() => {
    window.localStorage.clear();
    window.sessionStorage.clear();
    window.history.replaceState(null, "", "/");
    useLayoutLibraryStore.setState({ layouts: null });
  });

  function Harness({ onClose }: { onClose: () => void }) {
    return <LayoutPicker control={useRemoteLayout(SCREEN, send)} onClose={onClose} />;
  }

  it("offers saving only when the app has a library", () => {
    render(<Harness onClose={() => {}} />);
    expect(screen.getAllByRole("radio")).toHaveLength(7);
    expect(screen.queryByRole("textbox")).toBeNull();
    receive([{ id: "l1", name: "Bajista", updatedAt: 1, layout: stage }]);
    expect(screen.getAllByRole("radio")).toHaveLength(8);
    expect(screen.getByRole("textbox")).toBeTruthy();
  });

  it("picks one and closes with Escape", () => {
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    fireEvent.click(screen.getAllByRole("radio")[2]);
    expect(window.location.search).toBe("?layout=builtin-singer");
    onClose.mockClear();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });
});

describe("first visit", () => {
  beforeEach(() => {
    window.localStorage.clear();
    window.sessionStorage.clear();
    window.history.replaceState(null, "", "/");
    useLayoutLibraryStore.setState({ layouts: null });
  });

  it("asks until something is picked, and never again", () => {
    expect(mount().result.current.asking).toBe(true);
    // Reloaded without choosing.
    const { result } = mount();
    expect(result.current.asking).toBe(true);
    act(() => result.current.pick(DEVICE_LAYOUT));
    expect(result.current.asking).toBe(false);
    expect(mount().result.current.asking).toBe(false);
  });

  it("does not ask when the address already says it, also the device's own", () => {
    for (const id of ["builtin-singer", DEVICE_LAYOUT]) {
      window.localStorage.clear();
    window.sessionStorage.clear();
      window.history.replaceState(null, "", `/?layout=${id}`);
      const { result } = mount();
      expect(result.current.asking).toBe(false);
      expect(result.current.source).toBe(id);
      expect(result.current.missing).toBe(false);
    }
  });

  it("asks once who already used the remote here, offering the layout they made", () => {
    writeStoredLayout({ ...stage, customized: true });
    // Filled in by an earlier build, without anyone choosing.
    window.localStorage.setItem("libretracks.remote.layoutSource", DEVICE_LAYOUT);
    function Harness() {
      const control = useRemoteLayout(SCREEN, send);
      return control.asking ? <LayoutWelcome control={control} /> : <p>{control.source}</p>;
    }
    render(<Harness />);
    const options = screen.getAllByRole("button");
    expect(options).toHaveLength(7);
    fireEvent.click(options[0]);
    expect(screen.getByText(DEVICE_LAYOUT)).toBeTruthy();
    const { result } = mount();
    expect(result.current.asking).toBe(false);
    expect(sameDesign(result.current.layout, stage)).toBe(true);
  });

  it("does not offer a layout of their own to who never made one", () => {
    writeStoredLayout(defaultLayout("phone"));
    render(<LayoutWelcome control={mount().result.current} />);
    expect(screen.getAllByRole("button")).toHaveLength(6);
  });

  it("sets the device up with one tap, saved layouts included", () => {
    receive([{ id: "l1", name: "Bajista", updatedAt: 1, layout: stage }]);
    function Harness() {
      const control = useRemoteLayout(SCREEN, send);
      return control.asking ? <LayoutWelcome control={control} /> : <p>{control.source}</p>;
    }
    render(<Harness />);
    expect(screen.getAllByRole("button")).toHaveLength(7);
    fireEvent.click(screen.getByRole("button", { name: "Bajista" }));
    expect(screen.getByText("l1")).toBeTruthy();
    expect(window.location.search).toBe("?layout=l1");
  });

  it("not remembered, it lasts the connection and asks in the next one", () => {
    writeStoredLayout(stage);
    const { result } = mount();
    act(() => result.current.setRemember(false));
    act(() => result.current.pick("builtin-singer"));
    expect(window.location.search).toBe("");
    // A reload in the middle of a show.
    expect(mount().result.current.source).toBe("builtin-singer");
    expect(mount().result.current.asking).toBe(false);

    window.sessionStorage.clear();
    const next = mount().result;
    expect(next.current.asking).toBe(true);
    expect(next.current.remember).toBe(false);
    act(() => next.current.setRemember(true));
    act(() => next.current.pick("builtin-mixer"));
    window.sessionStorage.clear();
    expect(mount().result.current.asking).toBe(false);
  });

  it("can go back to asking from the picker", () => {
    window.history.replaceState(null, "", "/?layout=builtin-singer");
    function Harness() {
      return <LayoutPicker control={useRemoteLayout(SCREEN, send)} onClose={() => {}} />;
    }
    render(<Harness />);
    fireEvent.click(screen.getByRole("checkbox"));
    expect(window.location.search).toBe("");
    window.sessionStorage.clear();
    expect(mount().result.current.asking).toBe(true);
  });
});
