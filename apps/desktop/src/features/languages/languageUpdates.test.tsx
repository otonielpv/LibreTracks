import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LanguagesCatalog } from "@libretracks/shared/models";

const api = vi.hoisted(() => ({
  getInstalledLanguages: vi.fn(),
  getLanguagesCatalog: vi.fn(),
  downloadLanguage: vi.fn(),
  deleteLanguage: vi.fn(),
  listenToLanguageDownloadProgress: vi.fn(async () => () => {}),
}));
vi.mock("../transport/desktopApi", () => api);

import i18n from "../../shared/i18n";
import { useTransportStore } from "../transport/store";
import { CHECK_DELAY_MS, LanguageUpdateToast } from "./LanguageUpdateToast";
import { INITIAL_LANGUAGES_STATE, useLanguagesStore } from "./languagesStore";
import {
  CHECK_EVERY_MS,
  checkLanguageUpdates,
  SNOOZE_MS,
  snoozeLanguageUpdates,
  TEXTS_NOTICE_EVERY_MS,
} from "./languageUpdates";

const NOW = 1_800_000_000_000;
const pack = (outdated: boolean) => ({ available: true, installed: true, outdated, sizeBytes: 1 });
const catalog = (voice: boolean, texts = false, offline = false): LanguagesCatalog => ({
  offline,
  languages: [{ code: "uk", progress: 99, texts: pack(texts), voice: pack(voice) }],
});
const notice = () => useLanguagesStore.getState().updateNotice;
const playback = (playbackState: string) =>
  useTransportStore.setState({ playback: { playbackState } as never });

beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.clear();
  useLanguagesStore.setState({ ...INITIAL_LANGUAGES_STATE, voices: ["uk"] });
  useTransportStore.setState({ playback: null });
  await i18n.changeLanguage("en");
});

describe("checkLanguageUpdates", () => {
  it("does not touch the network without downloaded languages", async () => {
    useLanguagesStore.setState(INITIAL_LANGUAGES_STATE);
    await checkLanguageUpdates(NOW);
    expect(api.getLanguagesCatalog).not.toHaveBeenCalled();
  });

  it("asks once a day and says nothing when all is up to date", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog(false));
    await checkLanguageUpdates(NOW);
    await checkLanguageUpdates(NOW + CHECK_EVERY_MS - 1);
    expect(api.getLanguagesCatalog).toHaveBeenCalledTimes(1);
    expect(notice()).toBe(false);
    await checkLanguageUpdates(NOW + CHECK_EVERY_MS);
    expect(api.getLanguagesCatalog).toHaveBeenCalledTimes(2);
  });

  it("stays silent offline and tries again on the next start", async () => {
    api.getLanguagesCatalog.mockResolvedValueOnce(catalog(true, false, true));
    await checkLanguageUpdates(NOW);
    expect(useLanguagesStore.getState()).toMatchObject({ catalog: null, updateNotice: false });
    api.getLanguagesCatalog.mockRejectedValueOnce("no network");
    await checkLanguageUpdates(NOW);
    api.getLanguagesCatalog.mockResolvedValue(catalog(true));
    await checkLanguageUpdates(NOW);
    expect(notice()).toBe(true);
  });

  it("leaves a week after Later", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog(true));
    await checkLanguageUpdates(NOW);
    snoozeLanguageUpdates(NOW);
    expect(notice()).toBe(false);
    await checkLanguageUpdates(NOW + SNOOZE_MS - 1);
    expect(notice()).toBe(false);
    await checkLanguageUpdates(NOW + SNOOZE_MS);
    expect(notice()).toBe(true);
  });

  it("tells about texts alone every two weeks, about a voice at once", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog(false, true));
    await checkLanguageUpdates(NOW);
    expect(notice()).toBe(true);
    useLanguagesStore.setState({ updateNotice: false });
    await checkLanguageUpdates(NOW + CHECK_EVERY_MS);
    expect(notice()).toBe(false);
    await checkLanguageUpdates(NOW + TEXTS_NOTICE_EVERY_MS);
    expect(notice()).toBe(true);
    useLanguagesStore.setState({ updateNotice: false });
    api.getLanguagesCatalog.mockResolvedValue(catalog(true, true));
    await checkLanguageUpdates(NOW + TEXTS_NOTICE_EVERY_MS + CHECK_EVERY_MS);
    expect(notice()).toBe(true);
  });

  it("recovers from a clock that was set in the future", async () => {
    api.getLanguagesCatalog.mockResolvedValue(catalog(false));
    await checkLanguageUpdates(NOW + 1000 * CHECK_EVERY_MS);
    await checkLanguageUpdates(NOW);
    expect(api.getLanguagesCatalog).toHaveBeenCalledTimes(2);
  });
});

describe("LanguageUpdateToast", () => {
  const show = (voice = true, texts = false) => {
    useLanguagesStore.setState({ catalog: catalog(voice, texts).languages, updateNotice: true });
    render(<LanguageUpdateToast enabled={false} />);
  };

  it("checks a while after starting, only when enabled", async () => {
    vi.useFakeTimers();
    api.getLanguagesCatalog.mockResolvedValue(catalog(true));
    const { rerender } = render(<LanguageUpdateToast enabled={false} />);
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    expect(api.getLanguagesCatalog).not.toHaveBeenCalled();
    rerender(<LanguageUpdateToast enabled />);
    await act(() => vi.advanceTimersByTimeAsync(CHECK_DELAY_MS));
    vi.useRealTimers();
    expect(screen.getByRole("status").textContent).toMatch(/\(Voice guide\)/);
  });

  it("waits for the song to stop", () => {
    playback("playing");
    show();
    expect(screen.queryByRole("status")).toBeNull();
    act(() => playback("stopped"));
    expect(screen.getByRole("status")).toBeTruthy();
  });

  it("updates every outdated pack and goes away", async () => {
    api.downloadLanguage.mockResolvedValue({ texts: [], voices: ["uk"] });
    api.getLanguagesCatalog
      .mockResolvedValueOnce(catalog(false, true))
      .mockResolvedValue(catalog(false));
    show(true, true);
    fireEvent.click(screen.getByRole("button", { name: "Update" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(api.downloadLanguage.mock.calls).toEqual([["uk", "voice"], ["uk", "texts"]]);
    expect(notice()).toBe(false);
  });

  it("offers to try again when it fails", async () => {
    api.downloadLanguage.mockRejectedValue("download request failed");
    show();
    fireEvent.click(screen.getByRole("button", { name: "Update" }));
    expect(await screen.findByRole("button", { name: "Try again" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Later" }));
    expect(screen.queryByRole("status")).toBeNull();
  });
});
