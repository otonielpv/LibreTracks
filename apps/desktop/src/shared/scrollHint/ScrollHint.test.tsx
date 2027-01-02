// @vitest-environment jsdom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const platform = vi.hoisted(() => ({ isMobileApp: true }));
vi.mock("@libretracks/shared/desktopApi", () => ({
  get isMobileApp() {
    return platform.isMobileApp;
  },
}));

import { ScrollHint } from "./ScrollHint";

beforeEach(() => {
  platform.isMobileApp = true;
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** jsdom lays nothing out: the sizes of a bar with half its buttons hidden. */
function renderBar() {
  const view = render(
    <div>
      <div data-testid="bar" style={{ overflowX: "auto" }} ref={(el) => {
        if (!el) return;
        Object.defineProperty(el, "scrollWidth", { value: 400, configurable: true });
        Object.defineProperty(el, "clientWidth", { value: 200, configurable: true });
      }} />
      <ScrollHint />
    </div>,
  );
  const bar = view.getByTestId("bar");
  return { ...view, bar, hint: bar.nextElementSibling as HTMLElement };
}

describe("ScrollHint", () => {
  it("shows the arrow towards the hidden side and drops it at the end", async () => {
    const { bar, hint } = renderBar();
    await waitFor(() => expect(hint).toHaveProperty("dataset.axis", "x"));
    expect(hint.classList.contains("has-start")).toBe(false);
    expect(hint.classList.contains("has-end")).toBe(true);

    bar.scrollLeft = 200;
    fireEvent.scroll(bar);
    expect(hint.classList.contains("has-start")).toBe(true);
    expect(hint.classList.contains("has-end")).toBe(false);
  });

  it("scrolls the bar on a tap without the tap reaching what is around", async () => {
    const { bar, hint } = renderBar();
    await waitFor(() => expect(hint).toHaveProperty("dataset.axis", "x"));
    const scrollBy = vi.fn();
    bar.scrollBy = scrollBy as never;
    const outside = vi.fn();
    window.addEventListener("click", outside);
    window.addEventListener("mousedown", outside);

    const arrow = hint.querySelector(".is-end button")!;
    fireEvent.mouseDown(arrow);
    fireEvent.click(arrow);
    window.removeEventListener("click", outside);
    window.removeEventListener("mousedown", outside);

    expect(scrollBy).toHaveBeenCalledWith({ left: 150, behavior: "smooth" });
    expect(outside).not.toHaveBeenCalled();
  });

  it("adds nothing on desktop", () => {
    platform.isMobileApp = false;
    expect(renderBar().hint).toBeNull();
  });
});
