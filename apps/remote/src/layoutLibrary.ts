/**
 * Which layout this device shows, and where it comes from:
 *
 * - the device's own one, edited here and kept in this browser (as always);
 * - one that ships with the remote (`builtInLayouts.ts`);
 * - one of LibreTracks' library, shared by every device that picks it.
 *
 * Editing a shared one changes only this device's copy until it is saved to
 * LibreTracks, and picking a shared one never touches the device's own.
 */
import {
  LAYOUT_QUERY_PARAM,
  isBuiltInLayoutId,
  layoutIdFromSearch,
  type LibraryLayout,
} from "@libretracks/shared/remoteLayouts";

import { builtInLayout, type LayoutScreen } from "./builtInLayouts";
import { normalizeLayout, type RemoteLayout } from "./remoteLayout";

/** Not an id anything else can have. */
export const DEVICE_LAYOUT = "device";
/** A layout id, or `DEVICE_LAYOUT`. */
export type LayoutSource = string;

/** Only ever holds a choice someone made. Not `layoutSource`, which earlier
 * builds filled in by themselves: those devices have to be asked too. */
const SOURCE_STORAGE_KEY = "libretracks.remote.pickedLayout";
const REMEMBER_STORAGE_KEY = "libretracks.remote.rememberLayout";
const COPY_STORAGE_PREFIX = "libretracks.remote.layout:";

/** This device's copy of a shared layout. Of a library one it is kept even
 * unedited: deleting it in LibreTracks, or a slow answer when the page opens,
 * must not change what a musician has in front. */
export type LayoutCopy = {
  name: string;
  updatedAt: number;
  edited: boolean;
  layout: RemoteLayout;
};

function read(storage: "localStorage" | "sessionStorage", key: string): string | null {
  try {
    return window[storage].getItem(key);
  } catch {
    return null;
  }
}

function write(storage: "localStorage" | "sessionStorage", key: string, value: string | null): void {
  try {
    if (value === null) window[storage].removeItem(key);
    else window[storage].setItem(key, value);
  } catch {
    // Storage blocked: the address still carries a remembered one.
  }
}

/** Whether the choice outlives this connection. Yes unless someone said no. */
export function readRememberLayout(): boolean {
  return read("localStorage", REMEMBER_STORAGE_KEY) !== "0";
}

/** The address wins (a QR says which layout), then the one of this connection,
 * then the one remembered. */
export function readLayoutSource(): LayoutSource {
  return (
    layoutIdFromSearch(window.location.search) ??
    (read("sessionStorage", SOURCE_STORAGE_KEY) ||
      (readRememberLayout() && read("localStorage", SOURCE_STORAGE_KEY)) ||
      DEVICE_LAYOUT)
  );
}

/** Ask what this device is for: no layout in the address, none picked in this
 * connection, and none remembered. Having used the remote before does not count:
 * every device is asked once. */
export function shouldAskLayout(): boolean {
  if (layoutIdFromSearch(window.location.search) || read("sessionStorage", SOURCE_STORAGE_KEY)) return false;
  return !readRememberLayout() || !read("localStorage", SOURCE_STORAGE_KEY);
}

/** Remembered, it also goes in the address: a bookmark or an icon on the home
 * screen keeps opening what was on screen when it was made. Otherwise it lasts
 * as long as the tab, so that a reload in the middle of a show does not ask. */
export function writeLayoutSource(source: LayoutSource, remember: boolean): void {
  write("localStorage", REMEMBER_STORAGE_KEY, remember ? null : "0");
  write("localStorage", SOURCE_STORAGE_KEY, remember ? source : null);
  write("sessionStorage", SOURCE_STORAGE_KEY, remember ? null : source);
  const url = new URL(window.location.href);
  if (source === DEVICE_LAYOUT || !remember) url.searchParams.delete(LAYOUT_QUERY_PARAM);
  else url.searchParams.set(LAYOUT_QUERY_PARAM, source);
  if (url.href !== window.location.href) window.history.replaceState(window.history.state, "", url);
}

export function readLayoutCopy(id: string): LayoutCopy | null {
  try {
    const raw = window.localStorage.getItem(COPY_STORAGE_PREFIX + id);
    if (!raw) return null;
    const copy = JSON.parse(raw) as Partial<LayoutCopy>;
    if (!copy || typeof copy !== "object" || !copy.layout) return null;
    return {
      name: typeof copy.name === "string" ? copy.name : "",
      updatedAt: typeof copy.updatedAt === "number" ? copy.updatedAt : 0,
      edited: copy.edited === true,
      layout: normalizeLayout(copy.layout),
    };
  } catch {
    return null;
  }
}

export function writeLayoutCopy(id: string, copy: LayoutCopy | null): void {
  try {
    if (copy) window.localStorage.setItem(COPY_STORAGE_PREFIX + id, JSON.stringify(copy));
    else window.localStorage.removeItem(COPY_STORAGE_PREFIX + id);
  } catch {
    // Storage blocked: lasts while the page is open.
  }
}

/** A shared layout as LibreTracks has it, or null if it has none by that id. */
export function sharedLayout(
  id: string,
  library: readonly LibraryLayout[] | null,
  screen: LayoutScreen,
): RemoteLayout | null {
  if (isBuiltInLayoutId(id)) return builtInLayout(id, screen);
  const entry = library?.find((candidate) => candidate.id === id);
  return entry ? normalizeLayout(entry.layout) : null;
}

/** Same widgets, tabs and look. Which tab is open is not part of the design. */
export function sameDesign(a: RemoteLayout, b: RemoteLayout): boolean {
  const design = ({ tabs, placementMode, tabHeightRem }: RemoteLayout) =>
    JSON.stringify([
      tabs.map((tab) => [
        tab.name,
        tab.widgets.map((w) => [
          w.type, w.x, w.y, w.w, w.h, w.config ?? null,
          // Ids are not part of the design, but who is in which group is.
          w.groupId ? tab.widgets.findIndex((group) => group.id === w.groupId) : null,
        ]),
      ]),
      placementMode ?? "free",
      tabHeightRem ?? null,
    ]);
  return design(a) === design(b);
}

/** An id for a new library layout. Not `crypto.randomUUID`: the remote is
 * served over plain http, where browsers do not offer it. */
export function newLibraryLayoutId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(9));
  return `l${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}
