import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { getRemoteStrings } from "./i18n";

const STRINGS = getRemoteStrings();

/** A dialog over the remote: from the bottom on a phone, centred elsewhere
 * (`layoutPicker.css`). In the body, because a widget is a size container and
 * would trap a fixed element inside itself. */
export function Sheet({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const dialogRef = useRef<HTMLElement | null>(null);

  useEffect(() => dialogRef.current?.focus(), []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return createPortal(
    <div className="layout-picker-backdrop" role="presentation" onPointerDown={onClose}>
      <section
        ref={dialogRef}
        className="layout-picker"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        onPointerDown={(event) => event.stopPropagation()}
      >
        <header>
          <strong>{title}</strong>
          <button type="button" onClick={onClose} aria-label={STRINGS.close}>
            ×
          </button>
        </header>
        {children}
      </section>
    </div>,
    document.body,
  );
}
