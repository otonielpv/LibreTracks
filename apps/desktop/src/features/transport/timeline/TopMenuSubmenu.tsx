import type { ReactNode } from "react";

/**
 * A row of the top menus that opens its entries in a flyout to the right
 * (the CSS shows it on hover or keyboard focus; see `.lt-top-menu-subwrap`).
 */
export function TopMenuSubmenu({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="lt-top-menu-subwrap">
      <button type="button" role="menuitem" aria-haspopup="menu">
        <span>{label}</span>
        <span className="material-symbols-outlined" aria-hidden="true">
          arrow_right
        </span>
      </button>
      <div className="lt-top-menu-dropdown lt-top-menu-submenu" role="menu" aria-label={label}>
        {children}
      </div>
    </div>
  );
}
