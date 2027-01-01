import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { DEFAULT_SLIDE_LINES, projectionSong, projectionText } from "@libretracks/shared/charts/projection";
import { plainSlides } from "@libretracks/shared/charts/projectionFile";
import type { LyricsSoftware } from "@libretracks/shared/models";

import { formatStorageError } from "../transport/errors/formatTransportError";
import { useSongStore } from "../transport/songStore";
import { compareByText, songLyrics } from "./lyricsByText";
import { canCreatePresentations, type RegionReport } from "./lyricsApi";
import { afterImportKey, fileSongName, importsFiles, lyricsFile, plainLyricsFile } from "./lyricsFiles";
import type { LyricsFile } from "./lyricsApi";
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
  /** What the last button did, instead of the usual hint. */
  const [notice, setNotice] = useState<string | null>(null);
  const { chart, markers } = useMemo(() => songLyrics(song, report.regionId), [song, report.regionId]);
  const { changes, missing } = useMemo(() => compareByText(report, chart), [report, chart]);
  const made = useMemo(() => projectionText(chart, markers, lines), [chart, markers, lines]);
  // Only FreeShow reads `[Coro]` as a group: the others would project it.
  const parts = useMemo(
    () => (importsFiles(software) ? projectionSong(chart, markers, lines) : null),
    [software, chart, markers, lines],
  );
  const fileName = fileSongName(report);
  const text = parts ? plainSlides(parts) : (made?.text ?? "");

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
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(text))
      .then(() => setNotice(t("lyrics.fromSong.copied", { program })))
      .catch(() => setNotice(t("lyrics.fromSong.copyFailed")));
  };

  const save = (file: LyricsFile) => {
    handlers
      .saveFile(file)
      .then((saved) => {
        if (!saved) return;
        const more = afterImportKey(software);
        setNotice(
          [
            file.name === report.regionName
              ? t("lyrics.fromSong.saved", { program })
              : t("lyrics.fromSong.savedCopy", { program, name: file.name }),
            ...(more ? [t(more)] : []),
          ].join(" "),
        );
      })
      .catch((error) => setNotice(formatStorageError(String(error), t) ?? t("lyrics.fromSong.saveFailed")));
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
                setNotice(null);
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
            <pre>{text}</pre>
          </details>
          <div className="lt-lyrics-row">
            {canCreatePresentations(software) ? (
              <button type="button" className="lt-lyrics-btn is-primary" disabled={busy} onClick={create}>
                {busy
                  ? t("lyrics.fromSong.creating")
                  : t(linked ? "lyrics.fromSong.createCopy" : "lyrics.fromSong.create", { program })}
              </button>
            ) : null}
            {parts ? (
              <button
                type="button"
                className="lt-lyrics-btn is-primary"
                onClick={() => save(lyricsFile(software, fileName, parts))}
              >
                {t("lyrics.fromSong.saveFile")}
              </button>
            ) : null}
            {parts && software === "proPresenter" ? (
              <button type="button" className="lt-lyrics-btn" onClick={() => save(plainLyricsFile(fileName, parts))}>
                {t("lyrics.fromSong.saveText")}
              </button>
            ) : null}
            <button type="button" className="lt-lyrics-btn" onClick={copy}>
              {t("lyrics.fromSong.copy")}
            </button>
          </div>
          <small role="status">
            {notice ??
              (canCreatePresentations(software)
                ? t("lyrics.fromSong.safe")
                : t("lyrics.fromSong.cannotCreate", { program }))}
          </small>
        </div>
      ) : null}
    </>
  );
}
