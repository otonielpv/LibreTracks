import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { DEFAULT_SLIDE_LINES, projectionText } from "@libretracks/shared/charts/projection";
import type { LyricsSoftware } from "@libretracks/shared/models";

import { useSongStore } from "../transport/songStore";
import { compareByText, songLyrics } from "./lyricsByText";
import { canCreatePresentations, type RegionReport } from "./lyricsApi";
import type { LyricsHandlers } from "./lyricsHandlers";

const LINE_CHOICES = [1, 2, 3, 4];

/**
 * What the lyrics written in LibreTracks can do for the projection: say which
 * slides each part is when the presentation has no such groups, and make the
 * song where it is missing. Nothing that exists in the program is changed.
 */
export function LyricsFromSong({
  report,
  software,
  handlers,
  onSave,
}: {
  report: RegionReport;
  software: LyricsSoftware;
  handlers: LyricsHandlers;
  onSave: (work: Promise<unknown>) => void;
}) {
  const { t } = useTranslation();
  const song = useSongStore((state) => state.song);
  const [lines, setLines] = useState(DEFAULT_SLIDE_LINES);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState<"no" | "yes" | "failed">("no");
  const { chart, markers } = useMemo(() => songLyrics(song, report.regionId), [song, report.regionId]);
  const { changes, missing } = useMemo(() => compareByText(report, chart), [report, chart]);
  const made = useMemo(() => projectionText(chart, markers, lines), [chart, markers, lines]);

  const linked = report.linkState.state === "linked";
  const program = t(`lyrics.programs.${software}`);
  const offersText = made !== null && (!linked || missing.length > 0);
  if (changes.length === 0 && !offersText) return null;

  const create = () => {
    if (!made) return;
    setBusy(true);
    onSave(handlers.createPresentation(report.regionId, report.regionName, made.text).finally(() => setBusy(false)));
  };

  const copy = () => {
    if (!made) return;
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(made.text))
      .then(() => setCopied("yes"))
      .catch(() => setCopied("failed"));
  };

  return (
    <>
      {changes.length > 0 ? (
        <div className="lt-lyrics-probe lt-lyrics-from-song" role="group" aria-label={t("lyrics.fromSong.byTextTitle")}>
          <strong>{t("lyrics.fromSong.byTextTitle")}</strong>
          <p>{t("lyrics.fromSong.byText", { names: [...new Set(changes.map((change) => change.markerName))].join(", ") })}</p>
          <button
            type="button"
            className="lt-lyrics-btn is-primary"
            onClick={() =>
              onSave(
                handlers.setSlidesByLyrics(
                  report,
                  changes.map(({ markerId, indexes }) => ({ markerId, indexes })),
                ),
              )
            }
          >
            {t("lyrics.fromSong.useText", { count: changes.length })}
          </button>
        </div>
      ) : null}
      {offersText && made ? (
        <div className="lt-lyrics-probe lt-lyrics-from-song" role="group" aria-label={t("lyrics.fromSong.makeTitle")}>
          <strong>{t("lyrics.fromSong.makeTitle")}</strong>
          <p>
            {linked
              ? t("lyrics.fromSong.missing", { names: missing.join(", ") })
              : t("lyrics.fromSong.notThere", { program })}
          </p>
          <label>
            {t("lyrics.fromSong.lines")}{" "}
            <select
              className="lt-lyrics-select"
              value={lines}
              onChange={(event) => {
                setLines(Number(event.target.value));
                setCopied("no");
              }}
            >
              {LINE_CHOICES.map((count) => (
                <option key={count} value={count}>
                  {count}
                </option>
              ))}
            </select>
          </label>
          <details>
            <summary>{t("lyrics.fromSong.preview", { sections: made.sections, slides: made.slides })}</summary>
            <pre>{made.text}</pre>
          </details>
          <div className="lt-lyrics-row">
            {canCreatePresentations(software) ? (
              <button type="button" className="lt-lyrics-btn is-primary" disabled={busy} onClick={create}>
                {busy
                  ? t("lyrics.fromSong.creating")
                  : t(linked ? "lyrics.fromSong.createCopy" : "lyrics.fromSong.create", { program })}
              </button>
            ) : null}
            <button type="button" className="lt-lyrics-btn" onClick={copy}>
              {t("lyrics.fromSong.copy")}
            </button>
          </div>
          <small role="status">
            {copied === "yes"
              ? t("lyrics.fromSong.copied", { program })
              : copied === "failed"
                ? t("lyrics.fromSong.copyFailed")
                : canCreatePresentations(software)
                  ? t("lyrics.fromSong.safe")
                  : t("lyrics.fromSong.cannotCreate", { program })}
          </small>
        </div>
      ) : null}
    </>
  );
}
