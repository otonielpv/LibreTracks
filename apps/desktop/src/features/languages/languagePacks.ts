import type { InstalledLanguages, LanguagePackKind } from "@libretracks/shared/models";

import { applyDownloadedLocales } from "../../shared/i18n";
import { AVAILABLE_LANGUAGES } from "../../shared/i18n/resources";
import {
  deleteLanguage,
  downloadLanguage,
  getInstalledLanguages,
  getLanguagesCatalog,
  listenToLanguageDownloadProgress,
} from "../transport/desktopApi";
import { useLanguagesStore } from "./languagesStore";
import { recordFlowFailure } from "../telemetry/operationTelemetry";

async function applyInstalled(installed: InstalledLanguages, preferred?: string | null) {
  await applyDownloadedLocales(installed.texts, preferred);
  useLanguagesStore.setState({
    interfaceLanguages: [...AVAILABLE_LANGUAGES],
    voices: installed.voices,
  });
}

/**
 * Brings in the languages already on the device. Runs before the first paint,
 * so it gives up quickly: a slow disk must not hold the app back.
 */
export async function loadInstalledLanguages(timeoutMs = 2000): Promise<void> {
  const load = getInstalledLanguages()
    .then((installed) => applyInstalled(installed))
    .catch(() => undefined);
  await Promise.race([load, new Promise<void>((resolve) => setTimeout(resolve, timeoutMs))]);
}

export async function refreshLanguagesCatalog(): Promise<void> {
  useLanguagesStore.setState({ loadingCatalog: true, error: null });
  try {
    const { languages, offline } = await getLanguagesCatalog();
    useLanguagesStore.setState({ catalog: languages, offline });
  } catch (error) {
    void recordFlowFailure("languages", error);
    useLanguagesStore.setState({ error });
  } finally {
    useLanguagesStore.setState({ loadingCatalog: false });
  }
}

async function changePack(
  code: string,
  kind: LanguagePackKind,
  preferred: string | null,
  run: () => Promise<InstalledLanguages>,
): Promise<boolean> {
  if (useLanguagesStore.getState().busy) return false;
  useLanguagesStore.setState({ busy: { code, kind, percent: 0 }, error: null });
  const unlisten = await listenToLanguageDownloadProgress((event) => {
    if (event.code === code && event.kind === kind) {
      useLanguagesStore.setState({ busy: { code, kind, percent: event.percent } });
    }
  }).catch(() => undefined);
  try {
    await applyInstalled(await run(), preferred);
    await refreshLanguagesCatalog();
    return true;
  } catch (error) {
    void recordFlowFailure("languages", error);
    useLanguagesStore.setState({ error });
    return false;
  } finally {
    unlisten?.();
    useLanguagesStore.setState({ busy: null });
  }
}

/** `preferred`: the saved interface language, "" or null to follow the system. */
export function downloadLanguagePack(
  code: string,
  kind: LanguagePackKind,
  preferred: string | null,
): Promise<boolean> {
  return changePack(code, kind, preferred, () => downloadLanguage(code, kind));
}

export function removeLanguagePack(
  code: string,
  kind: LanguagePackKind,
  preferred: string | null,
): Promise<boolean> {
  return changePack(code, kind, preferred, () => deleteLanguage(code, kind));
}
