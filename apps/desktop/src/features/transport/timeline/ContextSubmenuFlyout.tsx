import { useLayoutEffect, useRef, useState } from "react";

import { getUiZoom } from "../../../shared/uiZoom";
import type { ContextMenuAction } from "../types";

type Props = {
  actions: ContextMenuAction[];
  /** The parent row, in viewport pixels. */
  anchor: DOMRect;
  disabled: boolean;
  onPick: (action: ContextMenuAction) => void;
};

/**
 * A submenu that opens beside its parent row instead of replacing the menu. It
 * is a sibling of the parent, not a child: the parent's backdrop-filter would
 * make it the containing block of a `position: fixed` child. Opens to the right
 * of the row and flips to the left when there is no room.
 */
export function ContextSubmenuFlyout({ actions, anchor, disabled, onPick }: Props) {
  const ref = useRef<HTMLDivElement | null>(null);
  const [place, setPlace] = useState<{ left: number; top: number; maxHeight: number }>({
    left: -9999,
    top: 0,
    maxHeight: 0,
  });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const zoom = getUiZoom() || 1;
    const margin = 8;
    const { width, height } = el.getBoundingClientRect();
    let left = anchor.right - 2;
    if (left + width + margin > window.innerWidth) left = anchor.left - width + 2;
    left = Math.max(margin, left);
    const maxHeight = window.innerHeight - margin * 2;
    const h = Math.min(height, maxHeight);
    // Level with the parent row, nudged up by the menu's own padding.
    const top = Math.max(margin, Math.min(anchor.top - 8, window.innerHeight - h - margin));
    setPlace({ left: left / zoom, top: top / zoom, maxHeight: maxHeight / zoom });
  }, [anchor, actions]);

  return (
    <div
      ref={ref}
      className="lt-context-menu lt-context-submenu"
      style={{ left: place.left, top: place.top, maxHeight: place.maxHeight || undefined }}
      onClick={(event) => event.stopPropagation()}
    >
      {actions.map((action) => (
        <button
          key={action.label}
          type="button"
          disabled={action.disabled || disabled}
          onClick={() => onPick(action)}
        >
          {action.swatch ? (
            <span
              className="lt-context-menu-swatch"
              style={{ background: action.swatch }}
              aria-hidden="true"
            />
          ) : null}
          <span className="lt-context-menu-label">{action.label}</span>
        </button>
      ))}
    </div>
  );
}
