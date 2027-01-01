import { isBuiltInLayoutId } from "@libretracks/shared/remoteLayouts";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { LayoutScreen } from "./builtInLayouts";
import {
  DEVICE_LAYOUT,
  newLibraryLayoutId,
  readLayoutCopy,
  readLayoutSource,
  readRememberLayout,
  sameDesign,
  sharedLayout,
  shouldAskLayout,
  writeLayoutCopy,
  writeLayoutSource,
  type LayoutSource,
} from "./layoutLibrary";
import { useLayoutLibraryStore } from "./layoutLibraryStore";
import {
  clearStoredLayout,
  defaultLayout,
  readStoredLayout,
  resolveStartupLayout,
  writeStoredLayout,
  type LayoutPresetProfile,
  type RemoteLayout,
} from "./remoteLayout";

/** LibreTracks answers a save by sending the library back; past this, it did
 * not take it (full, too large, or gone). */
const SAVE_TIMEOUT_MS = 6000;

export type SaveState = "idle" | "saving" | "saved" | "failed";

const readDeviceLayout = (profile: LayoutPresetProfile) => resolveStartupLayout(readStoredLayout(), profile);

/** The layout on screen, its edits and where they go (see `layoutLibrary`). */
export function useRemoteLayout(screen: LayoutScreen, send: (command: Record<string, unknown>) => boolean) {
  const library = useLayoutLibraryStore((state) => state.layouts);
  const [source, setSource] = useState<LayoutSource>(readLayoutSource);
  const [asking, setAsking] = useState(shouldAskLayout);
  const [remember, setRemember] = useState(readRememberLayout);
  const [deviceLayout, setDeviceLayout] = useState(() => readDeviceLayout(screen.profile));
  /** This device's edits of the shared layout on screen, if any. */
  const [edited, setEdited] = useState<RemoteLayout | null>(() => {
    const copy = source === DEVICE_LAYOUT ? null : readLayoutCopy(source);
    return copy?.edited ? copy.layout : null;
  });
  const [openTab, setOpenTab] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const baselineRef = useRef<{ shown: RemoteLayout; edited: RemoteLayout | null } | null>(null);

  const { profile, narrow, rows } = screen;
  const latest = useMemo(
    () => (source === DEVICE_LAYOUT ? null : sharedLayout(source, library, { profile, narrow, rows })),
    [source, library, profile, narrow, rows],
  );
  // LibreTracks no longer has it (or has not answered): the last one seen.
  const lastSeen = useMemo(
    () => (source === DEVICE_LAYOUT || latest ? null : readLayoutCopy(source)),
    [source, latest],
  );
  const base = latest ?? lastSeen?.layout ?? null;
  const missing = source !== DEVICE_LAYOUT && !base && !edited;
  /** What edits apply to: a layout nobody knows leaves the device's own. */
  const target = missing ? DEVICE_LAYOUT : source;
  const libraryEntry = library?.find((entry) => entry.id === target) ?? null;

  const design = target === DEVICE_LAYOUT ? deviceLayout : (edited ?? base ?? deviceLayout);
  const layout = useMemo(() => {
    // The device's own layout remembers its tab; a shared one opens on the
    // tab its author left, and stays where this person goes.
    const tab = target === DEVICE_LAYOUT ? null : openTab;
    return tab && design.tabs.some((candidate) => candidate.id === tab) ? { ...design, activeTabId: tab } : design;
  }, [design, openTab, target]);

  const name = libraryEntry?.name ?? readLayoutCopy(target)?.name ?? "";

  useEffect(() => {
    if (!libraryEntry || !latest || edited || editing) return;
    writeLayoutCopy(target, {
      name: libraryEntry.name,
      updatedAt: libraryEntry.updatedAt,
      edited: false,
      layout: latest,
    });
  }, [libraryEntry, latest, edited, editing, target]);

  // Keep the address and the remembered choice in step from the first render:
  // a QR picks the layout for good, not only for this visit. Not while asking,
  // though: reloading without choosing has to ask again.
  useEffect(() => {
    if (!asking) writeLayoutSource(source, remember);
  }, [source, asking, remember]);

  const keep = useCallback(
    (next: RemoteLayout | null) => {
      setEdited(next);
      if (next) {
        writeLayoutCopy(target, {
          name,
          updatedAt: libraryEntry?.updatedAt ?? 0,
          edited: true,
          layout: next,
        });
      } else if (isBuiltInLayoutId(target)) {
        writeLayoutCopy(target, null);
      } else if (latest && libraryEntry) {
        writeLayoutCopy(target, { name, updatedAt: libraryEntry.updatedAt, edited: false, layout: latest });
      } else if (lastSeen) {
        writeLayoutCopy(target, { ...lastSeen, edited: false });
      }
    },
    [target, name, libraryEntry, latest, lastSeen],
  );

  const update = useCallback(
    (next: RemoteLayout) => {
      if (target === DEVICE_LAYOUT) {
        setDeviceLayout(next);
        writeStoredLayout(next);
        return;
      }
      setOpenTab(next.activeTabId);
      // Moving between tabs is not editing.
      if (editing) keep(next);
    },
    [target, editing, keep],
  );

  const startEditing = useCallback(() => {
    baselineRef.current = { shown: layout, edited };
    // Frozen while editing: a new version from LibreTracks, or the toolbar
    // taking room, must not move things under the finger.
    if (target !== DEVICE_LAYOUT) setEdited(layout);
    setEditing(true);
  }, [layout, edited, target]);

  const stopEditing = useCallback(
    (cancel: boolean) => {
      const baseline = baselineRef.current;
      baselineRef.current = null;
      setEditing(false);
      if (!baseline) return;
      if (target === DEVICE_LAYOUT) {
        if (cancel) {
          setDeviceLayout(baseline.shown);
          writeStoredLayout(baseline.shown);
        }
        return;
      }
      const untouched = sameDesign(layout, baseline.shown);
      if (cancel || untouched) keep(baseline.edited);
      else keep(base && sameDesign(layout, base) ? null : layout);
    },
    [target, layout, base, keep],
  );

  /** Back to how it comes: the preset for this device, or the shared one. */
  const reset = useCallback(() => {
    if (target === DEVICE_LAYOUT) {
      clearStoredLayout();
      setDeviceLayout(defaultLayout(profile));
    } else if (base) {
      if (editing) setEdited(base);
      else keep(null);
    }
  }, [target, base, profile, editing, keep]);

  const pick = useCallback(
    (next: LayoutSource) => {
      const copy = next === DEVICE_LAYOUT ? null : readLayoutCopy(next);
      setEdited(copy?.edited ? copy.layout : null);
      setOpenTab(null);
      if (next === DEVICE_LAYOUT) setDeviceLayout(readDeviceLayout(profile));
      setSource(next);
      setAsking(false);
    },
    [profile],
  );

  // --- saving to LibreTracks ---------------------------------------------
  const [saveState, setSaveState] = useState<SaveState>("idle");
  const pendingRef = useRef<{ id: string; previous: number } | null>(null);
  const timerRef = useRef(0);

  const save = useCallback(
    (id: string, layoutName: string) => {
      window.clearTimeout(timerRef.current);
      const previous = library?.find((entry) => entry.id === id)?.updatedAt ?? 0;
      // A saved layout is a design, not a device's preset: it is shown as is.
      const design: RemoteLayout = { ...layout, customized: true };
      if (!send({ cmd: "saveLayout", id, name: layoutName, layout: design })) {
        setSaveState("failed");
        return;
      }
      pendingRef.current = { id, previous };
      setSaveState("saving");
      timerRef.current = window.setTimeout(() => {
        pendingRef.current = null;
        setSaveState("failed");
      }, SAVE_TIMEOUT_MS);
    },
    [layout, library, send],
  );

  useEffect(() => {
    const pending = pendingRef.current;
    const entry = pending && library?.find((candidate) => candidate.id === pending.id);
    if (!pending || !entry || entry.updatedAt === pending.previous) return;
    pendingRef.current = null;
    window.clearTimeout(timerRef.current);
    setSaveState("saved");
    // Being edited again already: those edits are newer than what was saved.
    if (editing) return;
    // From here on this device follows the shared one, like any other.
    writeLayoutCopy(entry.id, null);
    setEdited(null);
    setSource(entry.id);
  }, [library, editing]);

  useEffect(() => () => window.clearTimeout(timerRef.current), []);

  return {
    layout,
    update,
    editing,
    startEditing,
    finishEditing: useCallback(() => stopEditing(false), [stopEditing]),
    cancelEditing: useCallback(() => stopEditing(true), [stopEditing]),
    reset,
    library,
    /** Nothing picked yet: ask (`LayoutWelcome`). */
    asking,
    /** Open on this one next time, instead of asking. */
    remember,
    setRemember,
    /** What is on screen: `DEVICE_LAYOUT` or a layout id. */
    source: target,
    /** The one asked for, when nobody knows it. */
    missing,
    name,
    /** Edited here and not saved to LibreTracks. */
    edited: target !== DEVICE_LAYOUT && edited !== null && !editing,
    /** LibreTracks no longer has it: only this device's copy is left. */
    removed: target !== DEVICE_LAYOUT && !isBuiltInLayoutId(target) && library !== null && !libraryEntry,
    /** There is something to go back to. */
    canReset: base !== null && latest !== null,
    pick,
    saveState,
    clearSaveState: useCallback(() => setSaveState("idle"), []),
    saveChanges: useCallback(() => save(target, name), [save, target, name]),
    saveAsNew: useCallback((layoutName: string) => save(newLibraryLayoutId(), layoutName), [save]),
  };
}

export type RemoteLayoutControl = ReturnType<typeof useRemoteLayout>;
