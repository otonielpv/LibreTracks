import type { BuiltInLayoutId } from "@libretracks/shared/remoteLayouts";

import { getRemoteStrings } from "./i18n";
import type { RemoteLayoutControl } from "./useRemoteLayout";

const STRINGS = getRemoteStrings();

/** The layouts that come with the remote, as the picker and the first screen
 * present them. `icon` is an SVG path on a 24x24 canvas. */
export const BUILT_IN_OPTIONS: Record<BuiltInLayoutId, { name: string; hint: string; icon: string }> = {
  "builtin-full": {
    name: STRINGS.layoutFull,
    hint: STRINGS.layoutFullHint,
    icon: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
  },
  "builtin-singer": {
    name: STRINGS.layoutSinger,
    hint: STRINGS.layoutSingerHint,
    icon: "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3zM6 11a6 6 0 0 0 12 0M12 17v4M8.5 21h7",
  },
  "builtin-stage": {
    name: STRINGS.layoutStage,
    hint: STRINGS.layoutStageHint,
    icon: "M3 4h18v12H3zM12 16v4M8 20h8",
  },
  "builtin-director": {
    name: STRINGS.layoutDirector,
    hint: STRINGS.layoutDirectorHint,
    icon: "M5 5v14l8-7zM14 5v14l6-7z",
  },
  "builtin-drummer": {
    name: STRINGS.layoutDrummer,
    hint: STRINGS.layoutDrummerHint,
    icon: "M4 12c0-4 16-4 16 0s-16 4-16 0M4 12v6c0 4 16 4 16 0v-6M3 3l7 7M21 3l-7 7",
  },
  "builtin-mixer": {
    name: STRINGS.layoutMixer,
    hint: STRINGS.layoutMixerHint,
    icon: "M6 4v16M12 4v16M18 4v16M4 9h4M10 15h4M16 7h4",
  },
};

/** Keep the choice for next time, or ask on every connection. */
export function RememberLayout({ control }: { control: RemoteLayoutControl }) {
  return (
    <label className="layout-remember">
      <input
        type="checkbox"
        checked={control.remember}
        onChange={(event) => control.setRemember(event.currentTarget.checked)}
      />
      <span>
        <strong>{STRINGS.layoutRemember}</strong>
        <small>{STRINGS.layoutRememberHint}</small>
      </span>
    </label>
  );
}

/** For the ones someone made. */
export const SAVED_LAYOUT_ICON = "M4 4h7v9H4zM13 4h7v5h-7zM13 11h7v9h-7zM4 15h7v5H4z";

export function LayoutIcon({ path }: { path: string }) {
  return (
    <svg
      className="layout-option-icon"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d={path} />
    </svg>
  );
}
