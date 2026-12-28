import { afterEach, describe, expect, it, vi } from "vitest";

import { installKeepFieldAboveKeyboard } from "./keepFieldAboveKeyboard";

function setup(fieldBottom: number, inDialog = true) {
  const viewport = Object.assign(new EventTarget(), { height: window.innerHeight });
  vi.stubGlobal("visualViewport", viewport);
  document.body.innerHTML = `<div class="${inDialog ? "lt-modal-backdrop" : "other"}"><input /></div>`;
  const field = document.querySelector("input")!;
  field.getBoundingClientRect = () => ({ bottom: fieldBottom }) as DOMRect;
  const uninstall = installKeepFieldAboveKeyboard();
  field.focus();
  const keyboard = (height: number) => {
    viewport.height = height;
    viewport.dispatchEvent(new Event("resize"));
  };
  return { box: field.parentElement!, keyboard, uninstall };
}

describe("installKeepFieldAboveKeyboard", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  it("lifts the dialog just enough, and puts it back when the keyboard goes", () => {
    const { box, keyboard, uninstall } = setup(300);
    expect(box.style.translate).toBe("");
    keyboard(180);
    expect(box.style.translate).toBe("0 -132px");
    keyboard(window.innerHeight);
    expect(box.style.translate).toBe("");
    uninstall();
  });

  it("uses the height Android reports when the viewport says nothing", () => {
    const { box, uninstall } = setup(300);
    const native = window as { __ltKeyboardHeight?: number };
    native.__ltKeyboardHeight = window.innerHeight - 200;
    window.dispatchEvent(new Event("lt-keyboard"));
    expect(box.style.translate).toBe("0 -112px");
    delete native.__ltKeyboardHeight;
    window.dispatchEvent(new Event("lt-keyboard"));
    expect(box.style.translate).toBe("");
    uninstall();
  });

  it("leaves alone a field in sight and anything outside a dialog", () => {
    const visible = setup(100);
    visible.keyboard(180);
    expect(visible.box.style.translate).toBe("");
    visible.uninstall();
    const outside = setup(300, false);
    outside.keyboard(180);
    expect(outside.box.style.translate).toBe("");
    outside.uninstall();
  });
});
