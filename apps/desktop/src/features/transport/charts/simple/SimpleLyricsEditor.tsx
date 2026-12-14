import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";

import type { MarkerKind, SectionMarkerSummary, SongChart } from "@libretracks/shared/models";
import { addPart, applyPartEdit, chartPartEntries, chartParts, QUICK_PART_NAMES } from "@libretracks/shared/charts/chartParts";
import { parseChordPro } from "@libretracks/shared/charts/chordChart";
import { chartLinkFor, chartLinkLeadBeats, withChartLinkLead, withChartLinkPasses } from "@libretracks/shared/charts/chartSync";
import { plainToSectionLines, sectionToPlain } from "@libretracks/shared/charts/plainChart";

import { ChordView } from "./ChordPicker";

import { PartList } from "./PartList";
import { PasteSongDialog } from "./PasteSongDialog";
import "./SimpleLyricsEditor.css";

type SimpleLyricsEditorProps = {
  /** The editor's draft (the same one Advanced edits). */
  chart: SongChart | null;
  markers: readonly SectionMarkerSummary[];
  /** Bars each marker lasts (`markerBars`), shown on its row. */
  bars?: Readonly<Record<string, number>>;
  onChange: (chart: SongChart | null) => void;
  onSave: () => void;
  onImportFile: () => void;
  onImportPlanningCenter: (() => void) | null;
  /** "Save to Planning Center" (picking the song there when it did not come from it). */
  onSaveToPlanningCenter: (() => void) | null;
};

/**
 * The simple lyrics editor: the parts of the song on one side, a box where
 * the selected part is written "like on paper" on the other. Everything it
 * decides comes from `@libretracks/shared/charts/chartParts`; this only shows
 * it. The text box keeps what is typed and each change is written to the
 * draft right away, so saving never misses the last keystroke.
 */
export function SimpleLyricsEditor({
  chart,
  markers,
  bars,
  onChange,
  onSave,
  onImportFile,
  onImportPlanningCenter,
  onSaveToPlanningCenter,
}: SimpleLyricsEditorProps) {
  const { t, i18n } = useTranslation() as ReturnType<typeof useTranslation> & { i18n?: { language?: string } };
  const language: "es" | "en" = i18n?.language?.startsWith("en") ? "en" : "es";
  const parts = useMemo(() => chartParts(chart, markers), [chart, markers]);
  const hasMarkers = useMemo(() => markers.some((marker) => !marker.id.includes("~")), [markers]);
  // One row per marker, in song order, each with its own lyrics.
  const entries = useMemo(() => chartPartEntries(parts, markers), [parts, markers]);
  const [selectedKey, setSelectedKey] = useState<string | null>(() => entries[0]?.key ?? null);
  const entry = entries.find((candidate) => candidate.key === selectedKey) ?? null;
  /** Times each marker sings its part in a row ("Coro x2" from Planning
   * Center): the text is written once, so the row and the box say it. */
  const passes = useMemo(() => {
    const byKey: Record<string, number> = {};
    for (const candidate of entries) {
      const repeat = candidate.markerId ? (chartLinkFor(chart?.links ?? [], candidate.markerId)?.repeat ?? 1) : 1;
      if (repeat > 1) byKey[candidate.key] = repeat;
    }
    return byKey;
  }, [entries, chart?.links]);
  const selectedPasses = entry ? (passes[entry.key] ?? 1) : 1;
  /** The selected marker's link, when its passes can be set (same rule as
   * Advanced: recorded line times were tapped along one real pass). */
  const selectedLink = entry?.markerId && chart ? chartLinkFor(chart.links, entry.markerId) : null;
  const canSetPasses = Boolean(selectedLink && entry?.sung && (selectedLink.lineBeats?.length ?? 0) <= 1);
  const setPasses = (count: number) => {
    if (!chart || !entry?.markerId) return;
    emit({ ...chart, links: withChartLinkPasses(chart.links, entry.markerId, count) });
  };
  const selectedLead = chartLinkLeadBeats(selectedLink);
  const setLead = (beats: number) => {
    if (!chart || !entry?.markerId) return;
    emit({ ...chart, links: withChartLinkLead(chart.links, entry.markerId, beats) });
  };
  const selected = entry ? (parts.find((part) => part.key === entry.partKey) ?? null) : null;
  const [draft, setDraft] = useState<{ key: string | null; text: string }>(() => ({ key: selectedKey, text: selected?.plain ?? "" }));
  const [clearedTimes, setClearedTimes] = useState(false);
  const [pasteOpen, setPasteOpen] = useState(false);
  /** Write the text, or put chords by touch on the words. */
  const [view, setView] = useState<"text" | "chords">("text");

  /** The text this editor last wrote: another one means the draft was
   * replaced from outside (an import), and the box shows the new lyrics. */
  const writtenRef = useRef(chart?.text ?? "");
  const emit = (next: SongChart | null) => {
    writtenRef.current = next?.text ?? "";
    onChange(next);
  };

  // Another part, or the draft replaced from outside: show it.
  useEffect(() => {
    const replaced = (chart?.text ?? "") !== writtenRef.current;
    if (replaced) writtenRef.current = chart?.text ?? "";
    if (replaced || draft.key !== selectedKey) setDraft({ key: selectedKey, text: selected?.plain ?? "" });
  }, [chart?.text, draft.key, selectedKey, selected?.plain]);
  useEffect(() => {
    if (!entries.some((candidate) => candidate.key === selectedKey)) setSelectedKey(entries[0]?.key ?? null);
  }, [entries, selectedKey]);

  const select = (key: string) => {
    setSelectedKey(key);
    setClearedTimes(false);
  };

  const commit = (key: string, text: string) => {
    const result = applyPartEdit(chart, markers, key, text);
    if (result.clearedTimes) setClearedTimes(true);
    if (result.chart !== chart) emit(result.chart);
  };

  const type = (text: string) => {
    setDraft({ key: selectedKey, text });
    // An emptied part loses its section: wait until leaving the box.
    if (selected && text.trim()) commit(selected.key, text);
  };

  const add = (kind: MarkerKind) => {
    const added = addPart(chart, kind, language);
    emit(added.chart);
    select(added.key);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      onSave();
      return;
    }
    if (event.altKey && (event.key === "ArrowUp" || event.key === "ArrowDown") && entries.length > 0) {
      event.preventDefault();
      const at = Math.max(0, entries.findIndex((candidate) => candidate.key === selectedKey));
      const next = entries[Math.min(entries.length - 1, Math.max(0, at + (event.key === "ArrowUp" ? -1 : 1)))];
      select(next.key);
    }
  };

  return (
    <div className="lt-simple-lyrics" onKeyDown={onKeyDown}>
      <PartList
        entries={entries}
        selectedKey={selectedKey}
        passes={passes}
        bars={bars}
        onSelect={select}
        onAdd={hasMarkers ? null : add}
        quickName={(kind) => QUICK_PART_NAMES[language][kind] ?? kind}
      />
      <div className="lt-simple-lyrics-main">
        <div className="lt-chart-editor-row-actions lt-simple-lyrics-actions">
            <button type="button" className="lt-chart-editor-button" onClick={() => setPasteOpen(true)}>
              <span className="material-symbols-outlined" aria-hidden="true">content_paste</span>
              {t("simpleLyrics.pasteSong")}
            </button>
            <button type="button" className="lt-chart-editor-button" onClick={onImportFile}>
              <span className="material-symbols-outlined" aria-hidden="true">upload_file</span>
              {t("simpleLyrics.import")}
            </button>
            {onImportPlanningCenter ? (
              <button type="button" className="lt-chart-editor-button" onClick={onImportPlanningCenter}>
                <span className="material-symbols-outlined" aria-hidden="true">library_music</span>
                {t("chartSources.import.open")}
              </button>
            ) : null}
            {onSaveToPlanningCenter ? (
              <button type="button" className="lt-chart-editor-button" onClick={onSaveToPlanningCenter}>
                <span className="material-symbols-outlined" aria-hidden="true">cloud_upload</span>
                {t("chartSources.save.open")}
              </button>
            ) : null}
        </div>
        <span className="lt-settings-field-label lt-simple-lyrics-title">
          {entry ? t("simpleLyrics.textFor", { part: entry.label || "…" }) : t("simpleLyrics.choosePart")}
        </span>
        <div className="lt-chart-editor-modes lt-simple-lyrics-views" role="tablist" aria-label={t("simpleLyrics.viewLabel")}>
          {(["text", "chords"] as const).map((option) => (
            <button key={option} type="button" role="tab" aria-selected={view === option} disabled={!selected} onClick={() => setView(option)}>
              {t(option === "text" ? "simpleLyrics.viewText" : "simpleLyrics.viewChords")}
            </button>
          ))}
        </div>
        {selected && canSetPasses ? (
          <p className="lt-simple-lyrics-passes" role="note">
            <select
              className="lt-simple-lyrics-passes-select"
              value={selectedPasses}
              aria-label={t("liveChart.passesFor", { marker: entry?.label || "…" })}
              title={t("liveChart.passesHelp")}
              onChange={(event) => setPasses(Number(event.target.value))}
            >
              {[1, 2, 3, 4].map((count) => (
                <option key={count} value={count}>
                  ×{count}
                </option>
              ))}
            </select>
            {t("simpleLyrics.passesNote", { count: selectedPasses })}
          </p>
        ) : null}
        {selected && selectedLink && entry?.sung ? (
          <p className="lt-simple-lyrics-passes">
            <select
              className="lt-simple-lyrics-passes-select"
              value={selectedLead}
              aria-label={t("simpleLyrics.leadFor", { marker: entry?.label || "…" })}
              title={t("simpleLyrics.leadHelp")}
              onChange={(event) => setLead(Number(event.target.value))}
            >
              {[...new Set([0, 1, 2, 3, 4, 6, 8, selectedLead])]
                .sort((left, right) => left - right)
                .map((beats) => (
                  <option key={beats} value={beats}>
                    {beats === 0 ? t("simpleLyrics.leadNone") : t("simpleLyrics.leadBeats", { count: beats })}
                  </option>
                ))}
            </select>
            {t("simpleLyrics.leadNote")}
          </p>
        ) : null}
        {view === "chords" && selected ? (
          <ChordView
            lines={plainToSectionLines(draft.text)}
            songLines={chart ? parseChordPro(chart.text).sections.flatMap((section) => section.lines) : []}
            onChange={(lines) => type(sectionToPlain({ lines }))}
          />
        ) : (
        <textarea
          className="lt-simple-lyrics-textarea"
          value={selected ? draft.text : ""}
          disabled={!selected}
          spellCheck={false}
          placeholder={t("simpleLyrics.placeholder")}
          aria-label={entry ? t("simpleLyrics.textFor", { part: entry.label || "…" }) : t("simpleLyrics.choosePart")}
          onChange={(event) => type(event.target.value)}
          onBlur={() => {
            if (selected && !draft.text.trim()) commit(selected.key, draft.text);
          }}
        />
        )}
        {view === "text" ? <small>{t("simpleLyrics.help")}</small> : null}
        {clearedTimes ? (
          <p className="lt-simple-lyrics-notice" role="status">
            {t("simpleLyrics.clearedTimes")}
          </p>
        ) : null}
      </div>
      {pasteOpen ? (
        <PasteSongDialog
          chart={chart}
          markers={markers}
          language={language}
          onApply={(next, cleared) => {
            onChange(next);
            if (cleared) setClearedTimes(true);
            setPasteOpen(false);
          }}
          onClose={() => setPasteOpen(false)}
        />
      ) : null}
    </div>
  );
}
