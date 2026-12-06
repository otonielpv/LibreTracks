import { useTranslation } from "react-i18next";

type BusyOverlayProps = {
  visible: boolean;
  feedback: { message: string; detail?: string; percent?: number } | null;
};

// Shown for the whole of a long load (a 3 GB session import takes minutes), so
// it must cost the GPU next to nothing: no backdrop blur and no endless
// animation behind it. A full-window blur with a spinner and a sheen inside
// was recomputed every frame and held a church PC's GPU near 60% while
// FreeShow and OBS ran beside it (field report 2026-12-06). The bar glides
// between backend steps with a CSS transform transition instead of a
// requestAnimationFrame loop, which re-rendered the whole transport panel on
// every frame.
export function BusyOverlay({ visible, feedback }: BusyOverlayProps) {
  const { t } = useTranslation();
  if (!visible) return null;

  const percent =
    typeof feedback?.percent === "number"
      ? Math.max(0, Math.min(100, feedback.percent))
      : null;

  return (
    <div className="busy-overlay" aria-live="polite">
      <div className="busy-overlay-card">
        <div className="busy-overlay-heading">
          <span className="busy-overlay-spinner" aria-hidden="true" />
          <strong>{t("transport.shell.busyTitle")}</strong>
          {percent !== null ? (
            <span className="busy-overlay-percent">{Math.round(percent)}%</span>
          ) : null}
        </div>
        <p>{feedback?.message ?? t("transport.shell.busyDescription")}</p>
        {percent !== null ? (
          <div
            className="busy-overlay-progress"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(percent)}
            aria-valuetext={feedback?.message}
          >
            <span style={{ transform: `scaleX(${percent / 100})` }} />
          </div>
        ) : null}
        {feedback?.detail ? <small>{feedback.detail}</small> : null}
      </div>
    </div>
  );
}
