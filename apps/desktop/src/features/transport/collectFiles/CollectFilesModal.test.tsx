import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { CollectFilesProgressEvent, TransportSnapshot } from "../desktopApi";

const api = vi.hoisted(() => ({
  getCollectFilesSummary: vi.fn(),
  startCollectFilesIntoSession: vi.fn(),
  cancelCollectFiles: vi.fn(),
  listenToCollectFilesProgress: vi.fn(),
}));

vi.mock("../desktopApi", () => api);

import "../../../shared/i18n";
import { CollectFilesModal } from "./CollectFilesModal";
import { collectDoesNotFit, formatCollectSize } from "./collectFilesFormat";
import { useCollectFilesStore } from "./collectFilesStore";

const GB = 1024 ** 3;

function progress(partial: Partial<CollectFilesProgressEvent>): CollectFilesProgressEvent {
  return {
    percent: 0,
    copiedFiles: 0,
    totalFiles: 3,
    done: false,
    cancelled: false,
    error: null,
    snapshot: null,
    skippedFiles: 0,
    ...partial,
  };
}

describe("CollectFilesModal", () => {
  let emit: (event: CollectFilesProgressEvent) => void = () => {};

  beforeEach(() => {
    vi.clearAllMocks();
    useCollectFilesStore.setState({ open: true });
    api.listenToCollectFilesProgress.mockImplementation(
      async (handler: (event: CollectFilesProgressEvent) => void) => {
        emit = handler;
        return () => {};
      },
    );
    api.startCollectFilesIntoSession.mockResolvedValue(undefined);
  });

  it("shows what will be copied and hands the repointed session back", async () => {
    api.getCollectFilesSummary.mockResolvedValue({
      audioCount: 2,
      videoCount: 1,
      totalBytes: 10.5 * GB,
      missingCount: 1,
      freeBytes: 50 * GB,
    });
    const onCollected = vi.fn().mockResolvedValue(undefined);
    render(<CollectFilesModal onCollected={onCollected} />);

    expect(await screen.findByText(/Files to copy: 2 audio, 1 video \(10\.5 GB\)/)).toBeTruthy();
    expect(screen.getByText(/1 file is not on disk/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Collect" }));
    await waitFor(() => expect(api.startCollectFilesIntoSession).toHaveBeenCalled());
    // The listener is in place before the command starts.
    expect(api.listenToCollectFilesProgress.mock.invocationCallOrder[0]).toBeLessThan(
      api.startCollectFilesIntoSession.mock.invocationCallOrder[0],
    );

    act(() => emit(progress({ percent: 40, copiedFiles: 1 })));
    expect(screen.getByText("Copying files… 1/3")).toBeTruthy();

    const snapshot = { songRevision: 7 } as unknown as TransportSnapshot;
    act(() => emit(progress({ done: true, percent: 100, copiedFiles: 3, snapshot })));
    expect(screen.getByText(/Done: 3 files copied/)).toBeTruthy();
    expect(onCollected).toHaveBeenCalledWith(snapshot);
  });

  it("does not offer to collect what does not fit", async () => {
    api.getCollectFilesSummary.mockResolvedValue({
      audioCount: 1,
      videoCount: 0,
      totalBytes: 8 * GB,
      missingCount: 0,
      freeBytes: 2 * GB,
    });
    render(<CollectFilesModal onCollected={vi.fn()} />);

    expect(await screen.findByText(/They do not fit/)).toBeTruthy();
    expect(
      (screen.getByRole("button", { name: "Collect" }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });

  it("says so when everything is already inside the session", async () => {
    api.getCollectFilesSummary.mockResolvedValue({
      audioCount: 0,
      videoCount: 0,
      totalBytes: 0,
      missingCount: 0,
      freeBytes: null,
    });
    render(<CollectFilesModal onCollected={vi.fn()} />);

    expect(await screen.findByText(/already inside its folder/)).toBeTruthy();
  });

  it("stops on request and reports a partial collection", async () => {
    api.getCollectFilesSummary.mockResolvedValue({
      audioCount: 3,
      videoCount: 0,
      totalBytes: GB,
      missingCount: 0,
      freeBytes: null,
    });
    render(<CollectFilesModal onCollected={vi.fn()} />);
    fireEvent.click(await screen.findByRole("button", { name: "Collect" }));
    await waitFor(() => expect(api.startCollectFilesIntoSession).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(api.cancelCollectFiles).toHaveBeenCalled();
    act(() => emit(progress({ done: true, cancelled: true, copiedFiles: 1 })));
    expect(screen.getByText(/Stopped\. 1 file copied/)).toBeTruthy();
  });
});

describe("collect size helpers", () => {
  it("formats MB below a gigabyte and GB above", () => {
    expect(formatCollectSize(300 * 1024 ** 2)).toBe("300 MB");
    expect(formatCollectSize(10.5 * GB)).toBe("10.5 GB");
  });

  it("only refuses when the free space is known and too small", () => {
    expect(collectDoesNotFit(5 * GB, 2 * GB)).toBe(true);
    expect(collectDoesNotFit(5 * GB, null)).toBe(false);
    expect(collectDoesNotFit(GB, 2 * GB)).toBe(false);
  });
});
