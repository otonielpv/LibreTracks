import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  cancelCollectFiles,
  getCollectFilesSummary,
  listenToCollectFilesProgress,
  startCollectFilesIntoSession,
  type CollectFilesSummary,
  type TransportSnapshot,
} from "../desktopApi";
import { formatTransportError } from "../errors/formatTransportError";
import { collectDoesNotFit, formatCollectSize } from "./collectFilesFormat";
import { useCollectFilesStore } from "./collectFilesStore";
import { observeCommand } from "../../telemetry/operationTelemetry";

type Phase =
  | { kind: "loading" }
  | { kind: "confirm"; summary: CollectFilesSummary }
  | { kind: "copying"; percent: number; copied: number; total: number; stopping: boolean }
  | { kind: "done"; copied: number; skipped: number; cancelled: boolean }
  | { kind: "error"; message: string };

type Props = {
  /**
   * The session now points at the copies: publish the snapshot and reload
   * the song view and the library, whose paths changed.
   */
  onCollected: (snapshot: TransportSnapshot) => Promise<void>;
};

/**
 * "Recopilar archivos en la sesión": copy the audio and video the session
 * uses from outside its folder into it, so the folder is self-contained (no
 * external drive needed at the gig). Shows what will be copied, copies with
 * progress and can stop; the originals are never touched.
 */
export function CollectFilesModal({ onCollected }: Props) {
  const open = useCollectFilesStore((state) => state.open);
  const close = useCollectFilesStore((state) => state.close);
  if (!open) {
    return null;
  }
  return <CollectFilesDialog onClose={close} onCollected={onCollected} />;
}

function CollectFilesDialog({
  onClose,
  onCollected,
}: Props & { onClose: () => void }) {
  const { t } = useTranslation();
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const unlistenRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    let alive = true;
    getCollectFilesSummary()
      .then((summary) => {
        if (alive) setPhase({ kind: "confirm", summary });
      })
      .catch((error: unknown) => {
        if (alive) setPhase({ kind: "error", message: formatTransportError(error, t) });
      });
    return () => {
      alive = false;
      unlistenRef.current?.();
      unlistenRef.current = null;
    };
  }, [t]);

  const start = async (summary: CollectFilesSummary) => {
    const total = summary.audioCount + summary.videoCount;
    setPhase({ kind: "copying", percent: 0, copied: 0, total, stopping: false });
    try {
      // Listen BEFORE starting, or a small collection can finish unheard.
      unlistenRef.current = await listenToCollectFilesProgress((event) => {
        if (!event.done) {
          setPhase((current) =>
            current.kind === "copying"
              ? { ...current, percent: event.percent, copied: event.copiedFiles }
              : current,
          );
          return;
        }
        unlistenRef.current?.();
        unlistenRef.current = null;
        observeCommand(
          "start_collect_files_into_session",
          undefined,
          event.error
            ? { ok: false, error: event.error }
            : { ok: true, result: { cancelled: event.cancelled } },
        );
        if (event.error) {
          setPhase({ kind: "error", message: formatTransportError(new Error(event.error), t) });
          return;
        }
        setPhase({
          kind: "done",
          copied: event.copiedFiles,
          skipped: event.skippedFiles,
          cancelled: event.cancelled,
        });
        if (event.snapshot) {
          void onCollected(event.snapshot);
        }
      });
      await startCollectFilesIntoSession();
    } catch (error) {
      unlistenRef.current?.();
      unlistenRef.current = null;
      setPhase({ kind: "error", message: formatTransportError(error, t) });
    }
  };

  const stop = () => {
    setPhase((current) =>
      current.kind === "copying" ? { ...current, stopping: true } : current,
    );
    void cancelCollectFiles();
  };

  const copying = phase.kind === "copying";

  return (
    <div className="lt-modal-backdrop" onClick={copying ? undefined : onClose}>
      <section
        className="lt-settings-modal lt-export-modal lt-render-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="lt-collect-files-title"
        onClick={(event) => event.stopPropagation()}
      >
        <header className="lt-settings-modal-header">
          <div>
            <span className="lt-settings-modal-eyebrow">
              {t("transport.collectFiles.eyebrow")}
            </span>
            <h2 id="lt-collect-files-title">{t("transport.collectFiles.title")}</h2>
            <p>{t("transport.collectFiles.intro")}</p>
          </div>
        </header>

        <div className="lt-settings-modal-body lt-render-modal-body" aria-live="polite">
          {phase.kind === "loading" ? (
            <p className="lt-render-status">{t("transport.collectFiles.loading")}</p>
          ) : null}
          {phase.kind === "confirm" ? <ConfirmBody summary={phase.summary} /> : null}
          {phase.kind === "copying" ? (
            <>
              <p className="lt-render-status">
                {phase.stopping
                  ? t("transport.collectFiles.stopping")
                  : t("transport.collectFiles.copying", {
                      done: phase.copied,
                      total: phase.total,
                    })}
              </p>
              <div
                className="lt-render-progress"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={phase.percent}
              >
                <div className="lt-render-progress-fill" style={{ width: `${phase.percent}%` }} />
              </div>
            </>
          ) : null}
          {phase.kind === "done" ? (
            <>
              <p className="lt-render-status">
                {phase.cancelled
                  ? t("transport.collectFiles.stopped", { count: phase.copied })
                  : t("transport.collectFiles.done", { count: phase.copied })}
              </p>
              {phase.skipped > 0 ? (
                <p className="lt-render-warning">
                  {t("transport.collectFiles.skipped", { count: phase.skipped })}
                </p>
              ) : null}
            </>
          ) : null}
          {phase.kind === "error" ? (
            <p className="lt-render-warning">{phase.message}</p>
          ) : null}
        </div>

        <div className="lt-inline-actions lt-export-modal-actions">
          {phase.kind === "confirm" ? (
            <>
              <button type="button" className="lt-secondary-button" onClick={onClose}>
                {t("transport.collectFiles.cancel")}
              </button>
              <button
                type="button"
                className="is-primary"
                disabled={
                  phase.summary.audioCount + phase.summary.videoCount === 0 ||
                  collectDoesNotFit(phase.summary.totalBytes, phase.summary.freeBytes)
                }
                onClick={() => void start(phase.summary)}
              >
                {t("transport.collectFiles.collect")}
              </button>
            </>
          ) : null}
          {phase.kind === "copying" ? (
            <button
              type="button"
              className="lt-secondary-button"
              disabled={phase.stopping}
              onClick={stop}
            >
              {t("transport.collectFiles.stop")}
            </button>
          ) : null}
          {phase.kind === "loading" || phase.kind === "done" || phase.kind === "error" ? (
            <button type="button" className="is-primary" onClick={onClose}>
              {t("transport.collectFiles.close")}
            </button>
          ) : null}
        </div>
      </section>
    </div>
  );
}

function ConfirmBody({ summary }: { summary: CollectFilesSummary }) {
  const { t } = useTranslation();
  const count = summary.audioCount + summary.videoCount;
  if (count === 0) {
    return (
      <>
        <p className="lt-render-status">{t("transport.collectFiles.nothingToCollect")}</p>
        {summary.missingCount > 0 ? (
          <p className="lt-render-warning">
            {t("transport.collectFiles.missing", { count: summary.missingCount })}
          </p>
        ) : null}
      </>
    );
  }
  return (
    <>
      <p className="lt-render-status">
        {t("transport.collectFiles.summary", {
          audio: summary.audioCount,
          video: summary.videoCount,
          size: formatCollectSize(summary.totalBytes),
        })}
      </p>
      <p className="lt-render-hint">{t("transport.collectFiles.originalsKept")}</p>
      {summary.missingCount > 0 ? (
        <p className="lt-render-warning">
          {t("transport.collectFiles.missing", { count: summary.missingCount })}
        </p>
      ) : null}
      {collectDoesNotFit(summary.totalBytes, summary.freeBytes) ? (
        <p className="lt-render-warning">
          {t("transport.collectFiles.noSpace", {
            size: formatCollectSize(summary.totalBytes),
            free: formatCollectSize(summary.freeBytes ?? 0),
          })}
        </p>
      ) : null}
    </>
  );
}
