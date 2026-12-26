import { RhythmDock } from "../rhythm/RhythmDock";
import { useRhythmStore } from "../rhythm/rhythmStore";
import { SongCover } from "../songs/SongCoverImage";
import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import { appliedArrangementName } from "../structure/arrangementName";

import {
  formatBpm,
  getEffectiveBpmAt,
  markerColor,
  type AppSettings,
} from "@libretracks/shared/models";
import {
  buildLiveMarkerGroups,
  formatLiveClock,
  groupContainsMarker,
  liveMarkerGroupsForRegion,
  resolveLivePlaybackPosition,
} from "./liveMarkerModel";
import { useLiveMarkerPlayback } from "./useLiveMarkerPlayback";
import {
  calculateLiveProgress,
  useLiveProgressBars,
} from "./useLiveProgressBars";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { LiveChartPanel } from "../charts/LiveChartPanel";
import { SongGapVampToggle } from "./SongGapVampToggle";
import { SoundingKeyLabel } from "../keyChanges/SoundingKeyLabel";
import { SongReorderHandle } from "../songs/SongReorderHandle";
import {
  SONG_REORDER_ID_ATTRIBUTE,
  useSongReorder,
} from "../songs/useSongReorder";
import type { ViewMode } from "../uiStore";
import { ViewModeSwitcher } from "../timeline/ViewModeSwitcher";
import type { AccidentalPreference } from "@libretracks/shared/charts/personalChords";
import type {
  LiveViewSettings,
  PerformanceBindings,
} from "../songs/songViewBindings";
import "./LivePerformanceView.css";
import { markerCategory } from "../markerKinds";
import { useNumberKeySong } from "../keyboard/numberKeySong";
import { MidiMappable } from "../midi/MidiMappable";
import { SceneButtons } from "../scenes/SceneButtons";
import { SceneMenuButton, usePhoneScreen } from "../scenes/SceneMenuButton";
import { NumberInput } from "../../../shared/NumberInput";
import { useFreeRotationWhile } from "../mobile/usePortraitWhileOpen";
import { crossfadeLinkSuffix } from "../crossfade/crossfadeWindows";

export type { LiveViewSettings };

type LivePerformanceViewProps = Omit<PerformanceBindings, "onSeek"> & {
  /** Absent when the view is not part of the editor (network-session guest
   * screen): then `headerStart` takes the view switcher's place. */
  onViewModeChange?: (mode: ViewMode) => void;
  headerStart?: ReactNode;
  /** False: read only. No jump settings, no song or marker actions, no vamp
   * and no cancel (a network-session viewer). Default true. */
  canControl?: boolean;
  /** False hides the lyrics editing tools. Default true. */
  canEditChart?: boolean;
  /** This device's own chord shift and spelling (network-session guests). */
  chartExtraSemitones?: number;
  chartAccidentals?: AccidentalPreference;
};

const CHART_OPEN_KEY = "lt.liveView.chartOpen";

/** Whether the lyrics panel is shown. A per-viewer convenience, so browser
 * storage; open by default so the feature is found. */
function readChartOpen(): boolean {
  try {
    return window.localStorage.getItem(CHART_OPEN_KEY) !== "false";
  } catch {
    return true;
  }
}

function writeChartOpen(open: boolean) {
  try {
    window.localStorage.setItem(CHART_OPEN_KEY, String(open));
  } catch {
    // Blocked storage: the panel just opens again next time.
  }
}

type SettingCardProps = {
  label: string;
  barsLabel: string;
  value: string;
  onChange: (value: string) => void;
  options: Array<{ value: string; label: string }>;
  bars?: number;
  onBarsChange?: (bars: number) => void;
  action?: ReactNode;
  /** MIDI Map mode: each option learns `${learnPrefix}${option.value}`. */
  learnPrefix?: string;
};

function SettingCard({
  label,
  barsLabel,
  value,
  onChange,
  options,
  bars,
  onBarsChange,
  action,
  learnPrefix,
}: SettingCardProps) {
  return (
    <div className="lt-live-setting-card">
      <span className="material-symbols-outlined" aria-hidden="true">tune</span>
      <span className="lt-live-setting-copy">
        <small>{label}</small>
        <span className="lt-live-setting-options" role="group" aria-label={label}>
          {options.map((option) => (
            <MidiMappable
              key={option.value}
              target={learnPrefix ? `${learnPrefix}${option.value}` : ""}
              label={`${label}: ${option.label}`}
            >
            <button
              type="button"
              className={option.value === value ? "is-active" : ""}
              aria-pressed={option.value === value}
              onClick={() => onChange(option.value)}
            >
              {option.label}
            </button>
            </MidiMappable>
          ))}
        </span>
      </span>
      {typeof bars === "number" && onBarsChange ? (
        <NumberInput
          className="lt-live-setting-bars"
          integer
          min={1}
          max={64}
          value={bars}
          aria-label={`${label}: ${barsLabel}`}
          onChange={onBarsChange}
        />
      ) : null}
      {action}
    </div>
  );
}

function LivePerformanceViewComponent({
  song,
  positionSecondsRef,
  settings,
  pendingMarkerId,
  pendingMarkerName,
  pendingJumpAtSeconds = null,
  activeVamp,
  onViewModeChange,
  headerStart,
  canControl: allowControl = true,
  canEditChart: allowEditChart = true,
  chartExtraSemitones = 0,
  chartAccidentals = "auto",
  onMarkerAction,
  onSongAction,
  onReorderSong,
  onChartChange,
  onToggleVamp,
  onCancelPendingJump,
  onGlobalJumpModeChange,
  onGlobalJumpBarsChange,
  onSongJumpTriggerChange,
  onSongJumpBarsChange,
  onSongTransitionModeChange,
  onVampModeChange,
  vampBetweenSongs = false,
  onVampBetweenSongsChange,
  onVampBarsChange,
}: LivePerformanceViewProps) {
  const permissions = useNetworkPermissions();
  const canControl = allowControl && permissions.canControl;
  const canEditChart = allowEditChart && permissions.canEdit;
  const { t } = useTranslation();
  const rhythmOpen = useRhythmStore((state) => state.openByView.live);
  const phoneScreen = usePhoneScreen();
  const allGroups = useMemo(
    () => buildLiveMarkerGroups(song.sectionMarkers),
    [song.sectionMarkers],
  );
  // MIDI Map mode: jump_marker_N counts the session's section markers in
  // time order, as the Rust dispatch does; cues are not jump targets.
  const markerJumpIndex = useMemo(
    () =>
      new Map(
        [...song.sectionMarkers]
          .filter((marker) => markerCategory(marker) === "section")
          .sort((left, right) => left.startSeconds - right.startSeconds)
          .map((marker, index) => [marker.id, index + 1]),
      ),
    [song.sectionMarkers],
  );
  const sortedRegions = useMemo(
    () => [...song.regions].sort((left, right) => left.startSeconds - right.startSeconds),
    [song.regions],
  );
  const [selectedRegionId, setSelectedRegionId] = useState<string | null>(() =>
    sortedRegions.find(
      (region) =>
        positionSecondsRef.current >= region.startSeconds &&
        positionSecondsRef.current < region.endSeconds,
    )?.id ?? sortedRegions[0]?.id ?? null,
  );
  const playback = useLiveMarkerPlayback(
    allGroups,
    sortedRegions,
    positionSecondsRef,
  );
  const rowRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const songChipRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const setlistRef = useRef<HTMLElement | null>(null);
  const sortedRegionIds = useMemo(
    () => sortedRegions.map((region) => region.id),
    [sortedRegions],
  );
  const songReorder = useSongReorder({
    itemIds: sortedRegionIds,
    containerRef: setlistRef,
    onReorder: onReorderSong,
  });
  // Lyrics ship behind a flag (see featureFlags): off, the live view is the
  // markers alone, as before the feature existed.
  const [chartOpenSetting, setChartOpen] = useState(() => readChartOpen());
  const chartOpen = FEATURE_FLAGS.lyrics && chartOpenSetting;
  const [chartExpanded, setChartExpanded] = useState(false);
  const toggleChartOpen = () => {
    setChartOpen((current) => {
      writeChartOpen(!current);
      return !current;
    });
    setChartExpanded(false);
  };
  const toggleChartExpanded = useCallback(() => setChartExpanded((current) => !current), []);
  // Letra a pantalla completa: la lista de la cabecera y su play.
  const chartSongs = useMemo(
    () => ({ onSelectSong: setSelectedRegionId, onPlaySong: onSongAction }),
    [onSongAction],
  );
  // Teléfono: con la letra a pantalla completa se puede girar a vertical.
  useFreeRotationWhile(chartOpen && chartExpanded);
  const markerProgressFillRef = useRef<HTMLSpanElement | null>(null);
  const songProgressFillRef = useRef<HTMLSpanElement | null>(null);
  const lastPlaybackRegionIdRef = useRef<string | null>(null);
  const currentRegion =
    sortedRegions.find((region) => region.id === playback.currentRegionId) ?? null;
  const selectedRegion =
    sortedRegions.find((region) => region.id === selectedRegionId) ??
    currentRegion ??
    sortedRegions[0] ??
    null;
  useNumberKeySong(selectedRegion?.id ?? null);
  const groups = useMemo(
    () => liveMarkerGroupsForRegion(allGroups, selectedRegion),
    [allGroups, selectedRegion],
  );
  // Only sections are numbered: the number is the key that jumps there.
  const sectionNumbers = useMemo(
    () =>
      new Map(
        groups
          .filter((group) => group.category === "section")
          .map((group, index) => [group.id, index + 1]),
      ),
    [groups],
  );
  const selectedPlayback = resolveLivePlaybackPosition(
    groups,
    sortedRegions,
    playback.positionSeconds,
  );
  const activeGroupIndex = groups.findIndex(
    (group) => group.id === selectedPlayback.activeGroupId,
  );
  const activeGroup = activeGroupIndex >= 0 ? groups[activeGroupIndex] : null;
  const nextGroup = activeGroupIndex >= 0 ? groups[activeGroupIndex + 1] ?? null : null;
  const currentRegionDuration = currentRegion
    ? Math.max(0, currentRegion.endSeconds - currentRegion.startSeconds)
    : 0;
  const currentRegionElapsed = currentRegion
    ? Math.max(
        0,
        Math.min(
          currentRegionDuration,
          playback.positionSeconds - currentRegion.startSeconds,
        ),
      )
    : 0;
  const currentRegionProgress = calculateLiveProgress(
    playback.positionSeconds,
    currentRegion?.startSeconds ?? null,
    currentRegion?.endSeconds ?? null,
  );
  const markerProgress = calculateLiveProgress(
    playback.positionSeconds,
    activeGroup?.startSeconds ?? null,
    nextGroup?.startSeconds ?? selectedRegion?.endSeconds ?? null,
  );
  const isVampActive = activeVamp !== null;
  const vampGroupId = useMemo(() => {
    if (!activeVamp) return null;
    return [...groups]
      .reverse()
      .find((group) => group.startSeconds <= activeVamp.startSeconds + 0.001)?.id ?? null;
  }, [activeVamp, groups]);

  useLiveProgressBars({
    positionSecondsRef,
    markerStartSeconds: activeGroup?.startSeconds ?? null,
    markerEndSeconds: nextGroup?.startSeconds ?? selectedRegion?.endSeconds ?? null,
    regionStartSeconds: currentRegion?.startSeconds ?? null,
    regionEndSeconds: currentRegion?.endSeconds ?? null,
    markerFillRef: markerProgressFillRef,
    songFillRef: songProgressFillRef,
  });

  useEffect(() => {
    if (
      playback.currentRegionId &&
      playback.currentRegionId !== lastPlaybackRegionIdRef.current
    ) {
      lastPlaybackRegionIdRef.current = playback.currentRegionId;
      setSelectedRegionId(playback.currentRegionId);
    }
  }, [playback.currentRegionId]);

  // The song playing stays visible in the header strip.
  useEffect(() => {
    const chip = currentRegion ? songChipRefs.current[currentRegion.id] : null;
    chip?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [currentRegion?.id]);

  useEffect(() => {
    if (!selectedPlayback.activeGroupId) return;
    const row = rowRefs.current[selectedPlayback.activeGroupId];
    if (!row) return;
    const reduceMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    row.scrollIntoView({
      block: "center",
      inline: "nearest",
      behavior: reduceMotion ? "auto" : "smooth",
    });
  }, [selectedPlayback.activeGroupId]);

  const jumpOptions = [
    { value: "next_section", label: t("transport.jumpMode.sectionMarker") },
    { value: "next_cue", label: t("transport.jumpMode.cueMarker") },
    { value: "immediate", label: t("liveView.immediate") },
    { value: "after_bars", label: t("liveView.afterBars") },
    { value: "next_marker", label: t("liveView.nextMarker") },
  ];
  const songJumpOptions = [
    { value: "next_section", label: t("transport.jumpMode.sectionMarker") },
    { value: "next_cue", label: t("transport.jumpMode.cueMarker") },
    { value: "immediate", label: t("liveView.immediate") },
    { value: "region_end", label: t("liveView.regionEnd") },
    { value: "after_bars", label: t("liveView.afterBars") },
    { value: "next_marker", label: t("liveView.nextMarker") },
  ];
  const vampOptions = [
    { value: "section", label: t("transport.jumpMode.anyMarker") },
    { value: "section_marker", label: t("transport.jumpMode.sectionMarker") },
    { value: "cue", label: t("transport.jumpMode.cueMarker") },
    { value: "bars", label: t("liveView.bars") },
  ];
  const songTransitionOptions = [
    { value: "instant", label: t("liveView.cleanCut") },
    { value: "fade_out", label: t("liveView.fadeOut") },
  ];

  return (
    <main
      data-lt-view="live"
      className={`lt-live-view${rhythmOpen ? " has-rhythm" : ""}${chartOpen ? " has-chart" : ""}${chartOpen && chartExpanded ? " is-chart-expanded" : ""}`}
      aria-label={t("liveView.title")}
    >
      <header className="lt-live-header">
        {headerStart ?? (onViewModeChange ? (
          <ViewModeSwitcher value="live" onChange={onViewModeChange} />
        ) : null)}
        <div className="lt-live-heading">
          {currentRegion?.coverImage ? <SongCover region={currentRegion} /> : null}
          <span className="material-symbols-outlined" aria-hidden="true">stadium</span>
          <div><small>{t("liveView.title")}</small><strong>{currentRegion?.name ?? song.title}</strong></div>
        </div>
        <div className="lt-live-song-metrics">
          <span>{currentRegion ? `${formatBpm(getEffectiveBpmAt(song, currentRegion.startSeconds))} BPM` : `${formatBpm(song.bpm)} BPM`}</span>
          <SoundingKeyLabel region={currentRegion} />
        </div>
        <div className="lt-live-song-progress">
          <span className="lt-live-song-progress-times">
            {formatLiveClock(currentRegionElapsed)} / {formatLiveClock(currentRegionDuration)}
          </span>
          <span
            className="lt-live-song-progress-track"
            role="progressbar"
            aria-label={t("liveView.songProgress")}
            aria-valuenow={Math.round(currentRegionProgress * 100)}
          >
            <span ref={songProgressFillRef} />
          </span>
          <small className="lt-live-song-remaining">
            {t("liveView.remaining", {
              time: formatLiveClock(currentRegionDuration - currentRegionElapsed),
            })}
          </small>
        </div>
        <nav
          className="lt-live-region-buttons"
          aria-label={t("liveView.setlist")}
          ref={(node) => { setlistRef.current = node; }}
        >
          {sortedRegions.map((region, index) => (
            <Fragment key={region.id}>
            <div
              className={`lt-live-region-row${region.id === selectedRegion?.id ? " is-selected" : ""}${region.id === currentRegion?.id ? " is-playing" : ""}${region.id === pendingMarkerId ? " is-queued" : ""}${songReorder.enabled ? " has-reorder" : ""}`}
              ref={(node) => { songChipRefs.current[region.id] = node; }}
              {...{ [SONG_REORDER_ID_ATTRIBUTE]: region.id }}
            >
              {songReorder.enabled ? (
                <SongReorderHandle
                  name={region.name}
                  handleProps={songReorder.handleProps(region.id)}
                />
              ) : null}
              <button
                type="button"
                className="lt-live-region-select"
                aria-label={t("liveView.selectSong", { name: region.name })}
                onClick={() => setSelectedRegionId(region.id)}
                {...songReorder.surfaceProps(region.id)}
              >
                <span>{index + 1}</span>{region.name}
                {appliedArrangementName(region) ? (
                  <em className="lt-live-region-arrangement">
                    {t("transport.structure.live.badge", { name: appliedArrangementName(region) })}
                  </em>
                ) : null}
                {region.id === pendingMarkerId ? (
                  <em className="lt-live-region-queued">{t("liveView.queued")}</em>
                ) : null}
              </button>
              {canControl ? (
              <MidiMappable target={`action:jump_song_${index + 1}`} label={region.name}>
              <button
                type="button"
                className="lt-live-region-play"
                aria-label={t("liveView.playSong", { name: region.name })}
                onClick={() => onSongAction(region)}
              >
                <span className="material-symbols-outlined" aria-hidden="true">play_arrow</span>
              </button>
              </MidiMappable>
              ) : null}
            </div>
            {/* Medley: esta y la siguiente van de corrido (sin pausa ni
                vamp). Un eslabón en el hueco entre las dos fichas. */}
            {region.flowsIntoNext && region.medley && index < sortedRegions.length - 1 ? (
              <span
                className="lt-live-medley-link"
                role="img"
                aria-label={`${t("transport.medley.badge", { name: region.medley })} · ${t("transport.medley.flowsAria")}${crossfadeLinkSuffix(t, sortedRegions[index + 1])}`}
                title={`${t("transport.medley.badge", { name: region.medley })} · ${t("transport.medley.flowsAria")}${crossfadeLinkSuffix(t, sortedRegions[index + 1])}`}
              >
                <span className="material-symbols-outlined" aria-hidden="true">link</span>
              </span>
            ) : null}
            </Fragment>
          ))}
        </nav>
        {FEATURE_FLAGS.lyrics ? (
        <div className="lt-live-header-tools lt-bottom-controls">
          <button
            type="button"
            className={`lt-live-chart-toggle${chartOpen ? " is-active" : ""}`}
            aria-pressed={chartOpen}
            aria-label={t("liveChart.toggle")}
            title={t("liveChart.toggle")}
            onClick={toggleChartOpen}
          >
            <span className="material-symbols-outlined" aria-hidden="true">lyrics</span>
            <span>{t("liveChart.toggleLabel")}</span>
          </button>
        </div>
        ) : null}
      </header>

      {canControl ? (
      <section className="lt-live-settings" aria-label={t("liveView.performanceSettings")}>
        <SettingCard
          label={t("liveView.markerJump")}
          learnPrefix="action:set_global_jump_mode_"
          barsLabel={t("liveView.bars")}
          value={settings.globalJumpMode}
          options={jumpOptions}
          onChange={(value) => onGlobalJumpModeChange(value as AppSettings["globalJumpMode"])}
          bars={settings.globalJumpMode === "after_bars" ? settings.globalJumpBars : undefined}
          onBarsChange={onGlobalJumpBarsChange}
        />
        <SettingCard
          label={t("liveView.songJump")}
          learnPrefix="action:set_song_jump_trigger_"
          barsLabel={t("liveView.bars")}
          value={settings.songJumpTrigger}
          options={songJumpOptions}
          onChange={(value) => onSongJumpTriggerChange(value as AppSettings["songJumpTrigger"])}
          bars={settings.songJumpTrigger === "after_bars" ? settings.songJumpBars : undefined}
          onBarsChange={onSongJumpBarsChange}
          action={(
            <span
              className="lt-live-song-transition"
              role="group"
              aria-label={t("liveView.songTransition")}
            >
              {songTransitionOptions.map((option) => (
                <MidiMappable key={option.value} target={`action:set_song_transition_${option.value}`} label={option.label}>
                <button
                  type="button"
                  className={settings.songTransitionMode === option.value ? "is-active" : ""}
                  aria-pressed={settings.songTransitionMode === option.value}
                  title={`${t("liveView.songTransition")}: ${option.label}`}
                  onClick={() => onSongTransitionModeChange(
                    option.value as AppSettings["songTransitionMode"],
                  )}
                >
                  {option.label}
                </button>
                </MidiMappable>
              ))}
            </span>
          )}
        />
        <SettingCard
          label={t("liveView.vampType")}
          learnPrefix="action:set_vamp_mode_"
          barsLabel={t("liveView.bars")}
          value={settings.vampMode}
          options={vampOptions}
          onChange={(value) => onVampModeChange(value as AppSettings["vampMode"])}
          bars={settings.vampMode === "bars" ? settings.vampBars : undefined}
          onBarsChange={onVampBarsChange}
          action={(
            <span className="lt-live-vamp-actions">
              {onVampBetweenSongsChange ? (
                <SongGapVampToggle
                  enabled={vampBetweenSongs}
                  onChange={onVampBetweenSongsChange}
                />
              ) : null}
              <MidiMappable target="action:toggle_vamp" label="VAMP">
              <button type="button" className={`lt-live-vamp${isVampActive ? " is-active" : ""}`} aria-pressed={isVampActive} onClick={(event) => { event.preventDefault(); onToggleVamp(); }}>
                VAMP
              </button>
              </MidiMappable>
            </span>
          )}
        />
      </section>
      ) : null}

      <section className="lt-live-cue-panel" aria-labelledby="lt-live-cue-title">
        <div className="lt-live-section-title">
          <h2 id="lt-live-cue-title">{t("liveView.markerMatrix")}</h2>
          <div className="lt-live-section-actions">
            <span className="lt-live-section-count">
              {selectedRegion?.name ?? "—"}
              {selectedRegion && appliedArrangementName(selectedRegion)
                ? ` · ${t("transport.structure.live.badge", { name: appliedArrangementName(selectedRegion) })}`
                : ""}
              {" · "}
              {groups.length} {t("liveView.markers")}
            </span>
            {canControl ? (
            <MidiMappable target="action:cancel_jump" label={t("liveView.cancelJump")}>
            <button
              type="button"
              className="lt-live-cancel"
              disabled={!pendingMarkerId}
              title={pendingMarkerName ? t("liveView.cancelNamedJump", { name: pendingMarkerName }) : t("liveView.noPendingJump")}
              onClick={onCancelPendingJump}
            >
              <span className="material-symbols-outlined" aria-hidden="true">cancel_schedule_send</span>
              <span>{t("liveView.cancelJump")}</span>
            </button>
            </MidiMappable>
            ) : null}
            {phoneScreen ? <SceneMenuButton className="lt-live-cancel" disabled={!canControl} /> : null}
          </div>
        </div>
        {phoneScreen ? null : <SceneButtons className="lt-live-scenes" disabled={!canControl} />}
        <div className="lt-live-cue-grid">
          {groups.map((group, index) => {
            const isActive = group.id === selectedPlayback.activeGroupId;
            const isNext = group.id === selectedPlayback.nextGroupId;
            const isPending = pendingMarkerId
              ? groupContainsMarker(group, pendingMarkerId)
              : false;
            const isPast = activeGroupIndex >= 0 && index < activeGroupIndex;
            const isVampAnchor = group.id === vampGroupId;
            const jumpIndex = markerJumpIndex.get(group.primary.id);
            return (
              <MidiMappable
                key={group.id}
                target={canControl && jumpIndex ? `action:jump_marker_${jumpIndex}` : ""}
                label={group.primary.name}
              >
              <button
                type="button"
                ref={(node) => { rowRefs.current[group.id] = node; }}
                aria-disabled={canControl ? undefined : true}
                className={`lt-live-cue-row${canControl ? "" : " is-readonly"}${isActive ? " is-active" : ""}${isNext ? " is-next" : ""}${isPending ? " is-pending" : ""}${isPast ? " is-past" : ""}${isVampAnchor ? " is-vamp" : ""}${group.category === "cue" ? " is-cue" : ""}`}
                style={{ "--lt-live-marker-color": markerColor(group.primary) } as CSSProperties}
                onClick={canControl ? () => onMarkerAction(group.primary) : undefined}
              >
                <span className="lt-live-cue-index">{sectionNumbers.get(group.id)?.toString().padStart(2, "0")}</span>
                <span className="lt-live-cue-copy">
                  <span className="lt-live-cue-name-line">
                    <strong>{group.primary.name}</strong>
                    {group.category === "cue" ? <em>{t("liveView.warning")}</em> : null}
                    {isActive ? <em className="is-now">{t("liveView.now")}</em> : null}
                    {isPending ? <em className="is-queued">{t("liveView.queued")}</em> : null}
                    {/* La cuenta atras va en la LINEA DEL NOMBRE, no en una
                        linea propia al final de la fila. La lista se desplaza
                        para centrar la marca ACTIVA, asi que la SIGUIENTE
                        -que es la que lleva la cuenta atras- suele quedar a
                        medias por el borde inferior del scroll: lo ultimo de
                        la fila es justamente lo que se corta. Arriba se lee
                        aunque la fila salga a medias, y de paso se mira de un
                        vistazo junto al nombre, que es como se usa en directo. */}
                    {isNext && selectedPlayback.secondsToNextGroup !== null ? (
                      <em className="is-countdown">
                        <span className="lt-live-countdown-long">
                          {t("liveView.nextIn", { time: formatLiveClock(selectedPlayback.secondsToNextGroup) })}
                        </span>
                        <span className="lt-live-countdown-short" aria-hidden="true">
                          <span className="material-symbols-outlined">timer</span>
                          {formatLiveClock(selectedPlayback.secondsToNextGroup)}
                        </span>
                      </em>
                    ) : null}
                    {isVampAnchor ? (
                      <em
                        className="is-vamp"
                        title={settings.vampMode !== "bars"
                          ? t("liveView.vampSectionFeedback")
                          : t("liveView.vampBarsFeedback", { count: settings.vampBars })}
                      >
                        {settings.vampMode !== "bars"
                          ? t("liveView.vampSectionBadge")
                          : t("liveView.vampBarsBadge", { count: settings.vampBars })}
                      </em>
                    ) : null}
                  </span>
                  {group.cues.length > 0 ? (
                    <span className="lt-live-cue-warnings">
                      {group.cues.map((cue) => <span key={cue.id}>{t("liveView.warning")}: {cue.name}</span>)}
                    </span>
                  ) : null}
                  <span
                    className={`lt-live-cue-progress${isActive ? " is-active" : ""}`}
                    role={isActive ? "progressbar" : undefined}
                    aria-valuenow={isActive ? Math.round(markerProgress * 100) : undefined}
                    aria-hidden={!isActive}
                  >
                    <span ref={isActive ? markerProgressFillRef : undefined} />
                  </span>
                </span>
                <time>{formatLiveClock(group.startSeconds - (selectedRegion?.startSeconds ?? 0))}</time>
                <span className="material-symbols-outlined" aria-hidden="true">arrow_forward</span>
              </button>
              </MidiMappable>
            );
          })}
          {groups.length === 0 ? <p className="lt-live-empty">{t("liveView.noMarkers")}</p> : null}
        </div>
      </section>

      {chartOpen ? (
        <LiveChartPanel
          song={song}
          region={selectedRegion}
          positionSecondsRef={positionSecondsRef}
          pendingMarkerId={pendingMarkerId}
          pendingJumpAtSeconds={pendingJumpAtSeconds}
          activeVamp={activeVamp}
          expanded={chartExpanded}
          onToggleExpanded={toggleChartExpanded}
          onClose={toggleChartOpen}
          onChartChange={onChartChange}
          canEdit={canEditChart}
          extraSemitones={chartExtraSemitones}
          accidentals={chartAccidentals}
          songs={chartSongs}
        />
      ) : null}

      {/* Ritmo (plan drum-loops): se abre con el botón de la barra superior;
          acoplado al final, encoge la fila de cues o del chart. */}
      <RhythmDock view="live" songLoop={currentRegion?.loop ?? null} songRegionId={currentRegion?.id ?? null} />
    </main>
  );
}

export const LivePerformanceView = memo(LivePerformanceViewComponent);
