/** Air left between the field and the keyboard, in CSS px. */
const MARGIN_PX = 12;

/**
 * Lifts a dialog while the on-screen keyboard covers the field being typed in.
 *
 * Android's WebView does not shrink the window for the keyboard nor pan to the
 * focused field, so in landscape on a phone any field in the lower half of a
 * dialog was typed blind. Full screen it does not even change
 * `visualViewport`: MainActivity sends the keyboard's height as
 * `__ltKeyboardHeight` + an `lt-keyboard` event. Android only: iOS pans by
 * itself. Returns the uninstaller.
 */
export function installKeepFieldAboveKeyboard(): () => void {
  const viewport = window.visualViewport;
  let lifted: HTMLElement | null = null;
  const visibleHeight = () =>
    Math.min(
      viewport?.height ?? window.innerHeight,
      window.innerHeight - ((window as { __ltKeyboardHeight?: number }).__ltKeyboardHeight ?? 0),
    );

  const update = () => {
    const field = document.activeElement;
    const dialog =
      field instanceof HTMLElement && field.matches("input, textarea, select")
        ? field.closest<HTMLElement>(".lt-modal-backdrop")
        : null;
    // Measured from the dialog's own place, not from where it was lifted to.
    if (lifted) lifted.style.translate = "";
    lifted = null;
    const visible = visibleHeight();
    if (!field || !dialog || visible >= window.innerHeight) return;
    const covered = field.getBoundingClientRect().bottom + MARGIN_PX - visible;
    if (covered <= 0) return;
    dialog.style.translate = `0 ${-Math.ceil(covered)}px`;
    lifted = dialog;
  };

  viewport?.addEventListener("resize", update);
  window.addEventListener("lt-keyboard", update);
  document.addEventListener("focusin", update);
  return () => {
    viewport?.removeEventListener("resize", update);
    window.removeEventListener("lt-keyboard", update);
    document.removeEventListener("focusin", update);
    if (lifted) lifted.style.translate = "";
  };
}
