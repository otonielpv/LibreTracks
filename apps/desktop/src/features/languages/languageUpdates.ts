import { BUNDLED_LANGUAGES } from "@libretracks/shared/i18n/locales";
import type { LanguageCatalogEntry, LanguagePackKind } from "@libretracks/shared/models";

import i18n from "../../shared/i18n";
import { getLanguagesCatalog } from "../transport/desktopApi";
import { downloadLanguagePack } from "./languagePacks";
import { useLanguagesStore } from "./languagesStore";

/**
 * Looks on startup for newer versions of the languages on this device. Without
 * downloaded languages it never touches the network, and it only tells: what
 * is downloaded, and when, is up to the user (not in the middle of a show).
 */
export const LANGUAGE_UPDATES_STORAGE_KEY = "libretracks.languageUpdates.v1";

const DAY_MS = 24 * 60 * 60 * 1000;
export const CHECK_EVERY_MS = DAY_MS;
/** After "Later". */
export const SNOOZE_MS = 7 * DAY_MS;
/** Texts change with every few translated strings; voices, hardly ever. */
export const TEXTS_NOTICE_EVERY_MS = 14 * DAY_MS;

type Saved = { nextCheckAt: number; nextTextsNoticeAt: number };
export type LanguageUpdate = { code: string; kind: LanguagePackKind };

function readSaved(): Saved {
  try {
    const raw = JSON.parse(localStorage.getItem(LANGUAGE_UPDATES_STORAGE_KEY) ?? "{}") ?? {};
    return {
      nextCheckAt: Number(raw.nextCheckAt) || 0,
      nextTextsNoticeAt: Number(raw.nextTextsNoticeAt) || 0,
    };
  } catch {
    return { nextCheckAt: 0, nextTextsNoticeAt: 0 };
  }
}

function save(change: Partial<Saved>): void {
  try {
    localStorage.setItem(
      LANGUAGE_UPDATES_STORAGE_KEY,
      JSON.stringify({ ...readSaved(), ...change }),
    );
  } catch {
    // Storage off: it checks again on the next start.
  }
}

/** A date further away than any we write comes from a clock that was wrong. */
const isDue = (at: number, longest: number, now: number) => now >= at || at - now > longest;

export function languageUpdates(catalog: LanguageCatalogEntry[] | null): LanguageUpdate[] {
  return (catalog ?? []).flatMap((entry) =>
    (["voice", "texts"] as const)
      .filter((kind) => entry[kind].installed && entry[kind].outdated)
      .map((kind) => ({ code: entry.code, kind })),
  );
}

function hasDownloadedLanguages(): boolean {
  const { interfaceLanguages, voices } = useLanguagesStore.getState();
  return (
    voices.length > 0 || interfaceLanguages.some((code) => !BUNDLED_LANGUAGES.includes(code))
  );
}

export async function checkLanguageUpdates(now = Date.now()): Promise<void> {
  const saved = readSaved();
  if (!hasDownloadedLanguages() || !isDue(saved.nextCheckAt, SNOOZE_MS, now)) return;
  const found = await getLanguagesCatalog().catch(() => null);
  // Without internet it says nothing, and tries again on the next start.
  if (!found || found.offline) return;
  save({ nextCheckAt: now + CHECK_EVERY_MS });
  const updates = languageUpdates(found.languages);
  const worthTelling =
    updates.some(({ kind }) => kind === "voice") ||
    (updates.length > 0 && isDue(saved.nextTextsNoticeAt, TEXTS_NOTICE_EVERY_MS, now));
  if (!worthTelling) return;
  save({ nextTextsNoticeAt: now + TEXTS_NOTICE_EVERY_MS });
  useLanguagesStore.setState({ catalog: found.languages, offline: false, updateNotice: true });
}

export function snoozeLanguageUpdates(now = Date.now()): void {
  save({ nextCheckAt: now + SNOOZE_MS });
  useLanguagesStore.setState({ updateNotice: false });
}

/** Updates everything outdated, one pack at a time. False if one failed. */
export async function installLanguageUpdates(): Promise<boolean> {
  for (const { code, kind } of languageUpdates(useLanguagesStore.getState().catalog)) {
    if (!(await downloadLanguagePack(code, kind, i18n.language))) return false;
  }
  useLanguagesStore.setState({ updateNotice: false });
  return true;
}
