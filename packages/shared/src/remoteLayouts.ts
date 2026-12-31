/**
 * What the desktop app and the web remote share about remote layouts: the ids
 * of the ones that ship with the remote, the ones saved in LibreTracks'
 * library, and the link that opens the remote with one of them.
 */

/** Ids the library can never use (`BUILT_IN_PREFIX` in `libretracks-remote`). */
export const BUILT_IN_LAYOUT_PREFIX = "builtin-";

export const BUILT_IN_LAYOUT_IDS = [
  "builtin-full",
  "builtin-singer",
  "builtin-stage",
  "builtin-director",
  "builtin-drummer",
  "builtin-mixer",
] as const;

export type BuiltInLayoutId = (typeof BUILT_IN_LAYOUT_IDS)[number];

export function isBuiltInLayoutId(id: string): id is BuiltInLayoutId {
  return (BUILT_IN_LAYOUT_IDS as readonly string[]).includes(id);
}

/** A layout of the library. Mirrors Rust `LibraryLayout`; the layout itself is
 * validated by the remote (`normalizeLayout`). */
export type LibraryLayout = {
  id: string;
  name: string;
  /** Grows with every change: a different one is a different version. */
  updatedAt: number;
  layout: unknown;
};

export const LAYOUT_QUERY_PARAM = "layout";

/** The remote's address opening on a layout; the bare address without one. */
export function remoteLayoutUrl(origin: string, layoutId: string | null): string {
  const base = origin.replace(/\/+$/, "");
  return layoutId ? `${base}/?${LAYOUT_QUERY_PARAM}=${encodeURIComponent(layoutId)}` : base;
}

/** The layout a remote address asks for, if any. */
export function layoutIdFromSearch(search: string): string | null {
  const id = new URLSearchParams(search).get(LAYOUT_QUERY_PARAM)?.trim();
  return id && /^[A-Za-z0-9_-]{1,64}$/.test(id) ? id : null;
}
