import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { GridMenuButton } from "../grid/GridMenuButton";

import {
  formatBpm,
  formatTransposeSemitones,
  type SongRegionSummary,
} from "../desktopApi";
import { useTransportStore } from "../store";
import { useTimelineUIStore } from "../uiStore";
import type {
  GlobalJumpMode,
  SongJumpTrigger,
  SongTransitionMode,
  VampMode,
  ViewMode,
} from "../uiStore";
import { ViewModeSwitcher } from "./ViewModeSwitcher";
import { SongMasterMeter } from "../tracks/TrackMeter";
import { SongMasterEqButton } from "../eq/SongMasterEqButton";
import { isMobileApp } from "../desktopApi";
import { ReturnToSetlistChip } from "../setlist/ReturnToSetlistChip";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";
import { SongGapVampToggle } from "../live/SongGapVampToggle";
import { RegionTempoControl } from "./RegionTempoControl";
import { PendingPitchApplyBar } from "../tempo/PendingPitchApplyBar";
import { usePendingRegionPitch } from "../tempo/pendingPitchStore";
import { soundingPitchChangeIn, useSoundingKeyStore } from "../keyChanges/soundingKeyStore";
import { SnapIcon } from "./SnapIcon";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import { MidiMappable } from "../midi/MidiMappable";
import { NumberInput } from "../../../shared/NumberInput";

type RegionMasterFaderProps = {
  regionId: string;
  masterGain: number;
  disabled: boolean;
  onChange: (nextGain: number) => void;
  onCommit: () => void;
};

// Master fader snaps to unity (1.0) within ±3% of the slider range (0..2),
// matching the compact view's master snap so both views feel identical.
// Holding Shift while dragging bypasses the snap; double-click resets.
const MASTER_SNAP_TARGET = 1.0;
const MASTER_SNAP_THRESHOLD = 2.0 * 0.03;

function applyMasterSnap(value: number, bypass: boolean): number {
  if (bypass) return value;
  return Math.abs(value - MASTER_SNAP_TARGET) <= MASTER_SNAP_THRESHOLD
    ? MASTER_SNAP_TARGET
    : value;
}

function RegionMasterFaderComponent({
  regionId,
  masterGain,
  disabled,
  onChange,
  onCommit,
}: RegionMasterFaderProps) {
  const shiftPressedRef = useRef(false);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Shift") shiftPressedRef.current = true;
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Shift") shiftPressedRef.current = false;
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, []);

  return (
    <div className="lt-region-master-fader">
      <SongMasterMeter regionId={regionId} className="lt-region-master-fader-meter" />
      <input
        className="lt-region-master-fader-slider lt-fader is-master"
        aria-label="Region master gain"
        type="range"
        min={0}
        max={2}
        step={0.01}
        value={masterGain}
        disabled={disabled}
        onChange={(event) => {
          const next = Number(event.target.value) || 0;
          onChange(applyMasterSnap(next, shiftPressedRef.current));
        }}
        onDoubleClick={() => {
          onChange(MASTER_SNAP_TARGET);
          onCommit();
        }}
        onPointerUp={() => onCommit()}
        onPointerCancel={() => onCommit()}
        onKeyUp={(event) => {
          // Commit on arrow-key release so keyboard users get undo entries
          // matching what mouse users get on pointer-up.
          if (
            event.key === "ArrowUp" ||
            event.key === "ArrowDown" ||
            event.key === "ArrowLeft" ||
            event.key === "ArrowRight" ||
            event.key === "PageUp" ||
            event.key === "PageDown" ||
            event.key === "Home" ||
            event.key === "End"
          ) {
            onCommit();
          }
        }}
      />
    </div>
  );
}

const RegionMasterFader = memo(RegionMasterFaderComponent);

type TimelineToolbarProps = {
  snapEnabled: boolean;
  subdivisionPerBeat: number;
  selectedRegion: SongRegionSummary | null;
  globalJumpMode: GlobalJumpMode;
  globalJumpBars: number;
  songJumpTrigger: SongJumpTrigger;
  songJumpBars: number;
  songTransitionMode: SongTransitionMode;
  vampMode: VampMode;
  vampBars: number;
  isVampActive: boolean;
  pendingMarkerJumpLabel: string | null;
  isProjectEmpty: boolean;
  trackCount: number;
  clipCount: number;
  markerCount: number;
  followPlayheadEnabled: boolean;
  onToggleSnap: () => void;
  onToggleFollowPlayhead: () => void;
  onGlobalJumpModeChange: (mode: GlobalJumpMode) => void;
  onGlobalJumpBarsChange: (bars: number) => void;
  onSongJumpTriggerChange: (trigger: SongJumpTrigger) => void;
  onSongJumpBarsChange: (bars: number) => void;
  onSongTransitionModeChange: (mode: SongTransitionMode) => void;
  onVampModeChange: (mode: VampMode) => void;
  onVampBarsChange: (bars: number) => void;
  /** Optional: the vamp between songs toggle in the vamp popover. */
  vampBetweenSongs?: boolean;
  onVampBetweenSongsChange?: (enabled: boolean) => void;
  onToggleVamp: () => void;
  onCancelPendingJump: () => void;
  onSelectedRegionTransposeChange: (nextTransposeSemitones: number) => void;
  /** Effective timeline BPM at the start of the selected region. */
  selectedRegionEffectiveBpm: number;
  autoWarp?: boolean;
  onSelectedRegionWarpToggle: (nextEnabled: boolean) => void;
  onSelectedRegionTempoChange: (
    region: SongRegionSummary,
    nextBpm: number,
  ) => void;
  onSelectedRegionMasterGainChange: (nextMasterGain: number) => void;
  onSelectedRegionMasterGainCommit: () => void;
  viewMode: ViewMode;
  onViewModeChange: (mode: ViewMode) => void;
  /** Only meaningful in compact view: the compact mixer hides tracks
   * that don't have a clip in the active song when this is on.
   * Lifted to the toolbar so the toggle button has somewhere natural
   * to live, instead of stealing space from the mixer band. */
  compactMixerFilterActiveSong: boolean;
  onToggleCompactMixerFilterActiveSong: () => void;
  /** True when there's a song under the playhead — the filter has
   * something to act on. When false we render the button disabled so
   * the user gets a visual cue that toggling it won't change anything
   * right now. */
  compactMixerFilterAvailable: boolean;
  midiLearnMode: string | null;
  onMidiLearnTarget: (controlKey: string) => void;
};

type ControlGroupProps = {
  title: string;
  summary?: string;
  open: boolean;
  onToggleOpen: () => void;
  children?: ReactNode;
  details?: ReactNode;
  action?: ReactNode;
  className?: string;
  /**
   * Anclaje del tutorial. Lleva el nombre del atributo DOM a propósito: los
   * grupos de la barra son componentes, no `<div>`s, y un `data-lt-tour` puesto
   * en la llamada se quedaba en props sin llegar nunca al DOM — el recorrido de
   * directo no resaltaba nada. Este componente lo reenvía a su raíz, y
   * `tourSteps.test.ts` lo tiene en su lista de reenviadores comprobados.
   */
  "data-lt-tour"?: string;
};

export function ControlGroup({
  title,
  summary,
  open,
  onToggleOpen,
  children,
  details,
  action,
  className,
  "data-lt-tour": tourTarget,
}: ControlGroupProps) {
  const panel = open ? (
    <div className="lt-control-popover-panel" data-lt-control-popover-panel>
      <div className="lt-control-popover-header">
        <span>{title}</span>
        {summary ? <strong>{summary}</strong> : null}
      </div>
      <div className="lt-control-group-body">
        <div className="lt-control-group-actions">{children}</div>
        {details ? (
          <div className="lt-control-group-details">{details}</div>
        ) : null}
      </div>
    </div>
  ) : null;
  const renderPanelInDocument =
    open && document.documentElement.classList.contains("lt-mobile");

  return (
    <section
      className={`lt-control-group ${className ?? ""}`}
      data-lt-tour={tourTarget}
    >
      <div className="lt-control-group-main">
        <div className="lt-control-group-copy">
          <span className="lt-control-group-title">{title}</span>
          {summary ? <p>{summary}</p> : null}
        </div>
        {action ? (
          <div className="lt-control-group-action">{action}</div>
        ) : null}
        <div className={`lt-control-popover ${open ? "is-open" : ""}`}>
          <button
            type="button"
            className="lt-control-popover-trigger"
            aria-label={`${title} settings`}
            aria-expanded={open}
            onClick={onToggleOpen}
          >
            <span className="material-symbols-outlined">tune</span>
          </button>

          {renderPanelInDocument ? null : panel}
        </div>
      </div>
      {renderPanelInDocument
        ? createPortal(
            <div className={`lt-control-popover-portal ${className ?? ""}`}>
              {panel}
            </div>,
            document.body,
          )
        : null}
    </section>
  );
}

export function TimelineToolbar({
  snapEnabled,
  subdivisionPerBeat,
  selectedRegion,
  globalJumpMode,
  globalJumpBars,
  songJumpTrigger,
  songJumpBars,
  songTransitionMode,
  vampMode,
  vampBars,
  isVampActive,
  pendingMarkerJumpLabel,
  isProjectEmpty,
  trackCount,
  clipCount,
  markerCount,
  followPlayheadEnabled,
  onToggleSnap,
  onToggleFollowPlayhead,
  onGlobalJumpModeChange,
  onGlobalJumpBarsChange,
  onSongJumpTriggerChange,
  onSongJumpBarsChange,
  onSongTransitionModeChange,
  onVampModeChange,
  onVampBarsChange,
  vampBetweenSongs = false,
  onVampBetweenSongsChange,
  onToggleVamp,
  onCancelPendingJump,
  onSelectedRegionTransposeChange,
  selectedRegionEffectiveBpm,
  autoWarp = true,
  onSelectedRegionWarpToggle,
  onSelectedRegionTempoChange,
  onSelectedRegionMasterGainChange,
  onSelectedRegionMasterGainCommit,
  viewMode,
  onViewModeChange,
  compactMixerFilterActiveSong,
  onToggleCompactMixerFilterActiveSong,
  compactMixerFilterAvailable,
  midiLearnMode,
  onMidiLearnTarget,
}: TimelineToolbarProps) {
  const { t } = useTranslation();
  // Cambio de tono preparado: lo elegido y sin aplicar (ver pendingPitchStore).
  const pendingPitch = usePendingRegionPitch(selectedRegion?.id);
  // Pasado un cambio de tono de la pista de tono, lo que suena es el suyo:
  // se enseña y se edita ese (ver useSoundingTransposeChange).
  const soundingPitchChange = useSoundingKeyStore((state) =>
    soundingPitchChangeIn(state, selectedRegion?.id)?.semitones ?? null,
  );
  const shownTranspose =
    pendingPitch.transpose ?? soundingPitchChange ?? selectedRegion?.transposeSemitones ?? 0;
  const learnModeActive = midiLearnMode !== null;
  // Read here rather than threaded through the transport panel: only this
  // button and hooks/useFollowSongTracks use it.
  const followSongTracksEnabled = useTimelineUIStore(
    (state) => state.followSongTracksEnabled,
  );
  const toggleFollowSongTracks = useTimelineUIStore(
    (state) => state.toggleFollowSongTracksEnabled,
  );
  const [openGroup, setOpenGroup] = useState<
    "jump" | "vamp" | "song" | "region" | "warp" | "master" | null
  >(null);
  const toolbarRootRef = useRef<HTMLDivElement | null>(null);

  // Close any open popover when the user clicks/taps outside the toolbar.
  // Listening on pointerdown (capture) lets us react before the popover's
  // own handlers re-open another group on the same gesture.
  useEffect(() => {
    if (openGroup === null) return;
    const handlePointerDown = (event: PointerEvent) => {
      const root = toolbarRootRef.current;
      if (!root) return;
      if (event.target instanceof Node && root.contains(event.target)) return;
      if (
        event.target instanceof Element &&
        event.target.closest("[data-lt-control-popover-panel]")
      ) {
        return;
      }
      setOpenGroup(null);
    };
    document.addEventListener("pointerdown", handlePointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", handlePointerDown, true);
    };
  }, [openGroup]);
  const { canControl, canEdit } = useNetworkPermissions();
  const controlsDisabled = !canControl || (isProjectEmpty && !learnModeActive);
  const jumpSummary =
    globalJumpMode === "after_bars"
      ? `${globalJumpBars} bars`
      : globalJumpMode === "next_marker"
        ? t("transport.jumpMode.nextMarker")
        : globalJumpMode === "next_section"
          ? t("transport.jumpMode.nextSection")
          : globalJumpMode === "next_cue"
            ? t("transport.jumpMode.nextCue")
        : t("transport.jumpMode.immediate");
  const songJumpSummary =
    songJumpTrigger === "after_bars"
      ? `${songJumpBars} bars`
      : songJumpTrigger === "region_end"
        ? t("transport.jumpMode.regionEnd")
        : songJumpTrigger === "next_marker"
          ? t("transport.jumpMode.nextMarker")
          : songJumpTrigger === "next_section"
            ? t("transport.jumpMode.nextSection")
            : songJumpTrigger === "next_cue"
              ? t("transport.jumpMode.nextCue")
          : t("transport.jumpMode.immediate");
  const songTransitionSummary =
    songTransitionMode === "fade_out"
      ? t("timelineToolbar.songTransitionFadeOut")
      : t("timelineToolbar.songTransitionInstant");
  const songSummary = `${songJumpSummary} / ${songTransitionSummary}`;
  const regionSummary = selectedRegion
    ? `${formatTransposeSemitones(shownTranspose)} st`
    : t("timelineToolbar.regionTransposeNoSelection");
  const regionControlsDisabled = !canEdit || controlsDisabled || !selectedRegion;

  const warpEnabled = selectedRegion?.warpEnabled ?? false;
  const warpSourceBpm = selectedRegion?.warpSourceBpm ?? null;
  const warpRatio =
    warpEnabled &&
    warpSourceBpm &&
    warpSourceBpm > 0 &&
    selectedRegionEffectiveBpm > 0
      ? selectedRegionEffectiveBpm / warpSourceBpm
      : null;
  const warpSummary = selectedRegion
    ? autoWarp
      ? `${formatBpm(selectedRegionEffectiveBpm)} BPM`
      : warpEnabled && warpSourceBpm && warpRatio
      ? t("timelineToolbar.regionWarpRatioDisplay", {
          source: formatBpm(warpSourceBpm),
          target: formatBpm(selectedRegionEffectiveBpm),
          ratio: warpRatio.toFixed(3),
        })
      : t("timelineToolbar.regionWarpSummaryOff")
    : t("timelineToolbar.regionWarpNoSelection");
  const warpControlsDisabled = !canEdit || controlsDisabled || !selectedRegion;

  // Read the optimistic value (set during drag) if present, otherwise fall
  // back to the snapshot value. This is what lets the thumb track the
  // pointer with no IPC delay — same pattern as TrackMixer volume.
  const optimisticMasterGain = useTransportStore((state) =>
    selectedRegion ? state.optimisticRegionMaster[selectedRegion.id] : undefined,
  );
  const masterGain =
    optimisticMasterGain ?? selectedRegion?.master?.gain ?? 1.0;
  const masterGainDb =
    masterGain > 0 ? 20 * Math.log10(masterGain) : Number.NEGATIVE_INFINITY;
  const masterSummary = selectedRegion
    ? `${masterGain.toFixed(2)}× (${
        Number.isFinite(masterGainDb) ? `${masterGainDb.toFixed(1)} dB` : "-∞ dB"
      })`
    : t("timelineToolbar.regionMasterNoSelection");
  const masterControlsDisabled = !canEdit || controlsDisabled || !selectedRegion;

  const handleModeButtonClick = (learnKey: string, commit: () => void) => {
    if (learnModeActive) {
      onMidiLearnTarget(learnKey);
      return;
    }

    commit();
  };

  // On a phone the toolbar scrolls sideways: the cancel button goes before the
  // vamp and jump settings so a pending jump can be cancelled without
  // scrolling. On desktop it closes the row.
  const cancelJumpButton = (
    <MidiMappable target="action:cancel_jump">
    <button
      type="button"
      className={`lt-global-cancel-button ${pendingMarkerJumpLabel ? "is-warning" : ""}`}
      aria-label={t("timelineToolbar.cancelJump")}
      title={pendingMarkerJumpLabel ?? t("timelineToolbar.cancelJump")}
      disabled={!pendingMarkerJumpLabel && !learnModeActive}
      onClick={() => {
        if (learnModeActive) {
          onMidiLearnTarget("action:cancel_jump");
          return;
        }

        onCancelPendingJump();
      }}
    >
      <span className="material-symbols-outlined">close</span>
      <span>{t("timelineToolbar.cancelJump")}</span>
    </button>
    </MidiMappable>
  );

  return (
    <div className="lt-timeline-topline" ref={toolbarRootRef}>
      <div className="lt-timeline-meta">
        <div className="lt-timeline-controls lt-bottom-controls">
          <ViewModeSwitcher value={viewMode} onChange={onViewModeChange} />
          <ReturnToSetlistChip />

          {viewMode === "compact" ? (
            <button
              type="button"
              className={`lt-icon-button ${
                compactMixerFilterActiveSong ? "is-active" : ""
              }`}
              aria-label={
                compactMixerFilterActiveSong
                  ? t("timelineToolbar.mixerFilterShowAll")
                  : t("timelineToolbar.mixerFilterShowActive")
              }
              aria-pressed={compactMixerFilterActiveSong}
              title={
                compactMixerFilterAvailable
                  ? compactMixerFilterActiveSong
                    ? t("timelineToolbar.mixerFilterOn")
                    : t("timelineToolbar.mixerFilterOff")
                  : t("timelineToolbar.mixerFilterUnavailable")
              }
              disabled={
                !compactMixerFilterAvailable && !compactMixerFilterActiveSong
              }
              onClick={onToggleCompactMixerFilterActiveSong}
            >
              <span className="material-symbols-outlined">
                {compactMixerFilterActiveSong ? "filter_alt" : "filter_alt_off"}
              </span>
            </button>
          ) : null}

          <button
            type="button"
            className={`lt-icon-button ${snapEnabled ? "is-active" : ""}`}
            data-lt-tour={TOUR_TARGETS.toolbarSnap}
            aria-label={
              snapEnabled
                ? t("timelineToolbar.disableSnap")
                : t("timelineToolbar.enableSnap")
            }
            aria-pressed={snapEnabled}
            title={t("timelineToolbar.snapTitle", {
              subdivision: subdivisionPerBeat,
            })}
            onClick={onToggleSnap}
          >
            <SnapIcon enabled={snapEnabled} />
          </button>
          <GridMenuButton />

          {viewMode === "daw" ? (
            <button
              type="button"
              className={`lt-icon-button ${followPlayheadEnabled ? "is-active" : ""}`}
              aria-label={
                followPlayheadEnabled
                  ? t("timelineToolbar.disableFollowPlayhead")
                  : t("timelineToolbar.enableFollowPlayhead")
              }
              aria-pressed={followPlayheadEnabled}
              title={t("timelineToolbar.followPlayheadTitle")}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={onToggleFollowPlayhead}
            >
              <span className="material-symbols-outlined">my_location</span>
            </button>
          ) : null}

          {viewMode === "daw" ? (
            <button
              type="button"
              className={`lt-icon-button ${followSongTracksEnabled ? "is-active" : ""}`}
              aria-label={
                followSongTracksEnabled
                  ? t("timelineToolbar.disableFollowSongTracks")
                  : t("timelineToolbar.enableFollowSongTracks")
              }
              aria-pressed={followSongTracksEnabled}
              title={t("timelineToolbar.followSongTracksTitle")}
              disabled={isProjectEmpty}
              onClick={toggleFollowSongTracks}
            >
              <span className="material-symbols-outlined">vertical_align_top</span>
            </button>
          ) : null}

          {isMobileApp ? cancelJumpButton : null}

          <ControlGroup
            title={t("timelineToolbar.vampModeLabel")}
            summary={
              vampMode === "bars"
                ? `${vampBars} bars`
                : t(vampMode === "section_marker"
                    ? "transport.jumpMode.sectionMarker"
                    : vampMode === "cue"
                      ? "transport.jumpMode.cueMarker"
                      : "transport.jumpMode.anyMarker")
            }
            open={openGroup === "vamp"}
            onToggleOpen={() =>
              setOpenGroup((current) => (current === "vamp" ? null : "vamp"))
            }
            className="lt-control-group-vamp"
            data-lt-tour={TOUR_TARGETS.toolbarVamp}
            action={
              <MidiMappable target="action:toggle_vamp">
              <button
                type="button"
                className={`lt-compact-action lt-vamp-button ${isVampActive ? "is-active" : ""}`}
                aria-label={t("timelineToolbar.vampToggle")}
                disabled={controlsDisabled}
                onClick={() => {
                  if (learnModeActive) {
                    onMidiLearnTarget("action:toggle_vamp");
                    return;
                  }

                  onToggleVamp();
                }}
              >
                <span className="material-symbols-outlined">repeat</span>
                <span>{t("timelineToolbar.vampButton")}</span>
              </button>
              </MidiMappable>
            }
            details={
              <>
                {vampMode === "bars" ? (
                  <label className="lt-stepper-control">
                    <span>{t("timelineToolbar.vampBarsLabel")}</span>
                    <div className="lt-stepper-control-row">
                      <MidiMappable target="action:decrease_vamp_bars">
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.vampBarsAria")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget("action:decrease_vamp_bars");
                            return;
                          }

                          onVampBarsChange(Math.max(1, vampBars - 1));
                        }}
                      >
                        -
                      </button>
                      </MidiMappable>
                      <NumberInput
                        aria-label={t("timelineToolbar.vampBarsAria")}
                        integer
                        min={1}
                        step={1}
                        value={vampBars}
                        onPointerDown={(event) => {
                          if (!learnModeActive) {
                            return;
                          }

                          event.preventDefault();
                          event.stopPropagation();
                          onMidiLearnTarget("param:vamp_bars");
                        }}
                        onChange={onVampBarsChange}
                      />
                      <MidiMappable target="action:increase_vamp_bars">
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.vampBarsAria")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget("action:increase_vamp_bars");
                            return;
                          }

                          onVampBarsChange(vampBars + 1);
                        }}
                      >
                        +
                      </button>
                      </MidiMappable>
                    </div>
                  </label>
                ) : null}
                {onVampBetweenSongsChange ? (
                  <SongGapVampToggle
                    enabled={vampBetweenSongs}
                    onChange={onVampBetweenSongsChange}
                    disabled={controlsDisabled}
                  />
                ) : null}
              </>
            }
          >
            <div
              className="lt-segmented-control"
              role="group"
              aria-label={t("timelineToolbar.vampModeAria")}
            >
              <MidiMappable target="action:set_vamp_mode_section">
              <button
                type="button"
                className={vampMode === "section" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick("action:set_vamp_mode_section", () =>
                    onVampModeChange("section"),
                  )
                }
              >
                {t("transport.jumpMode.anyMarker")}
              </button>
              </MidiMappable>
              {(["section_marker", "cue"] as const).map((mode) => (
                <MidiMappable key={mode} target={`action:set_vamp_mode_${mode}`}>
                <button
                  type="button"
                  className={vampMode === mode ? "is-active" : ""}
                  disabled={controlsDisabled}
                  onClick={() => handleModeButtonClick(`action:set_vamp_mode_${mode}`, () => onVampModeChange(mode))}
                >
                  {t(mode === "section_marker" ? "transport.jumpMode.sectionMarker" : "transport.jumpMode.cueMarker")}
                </button>
                </MidiMappable>
              ))}
              <MidiMappable target="action:set_vamp_mode_bars">
              <button
                type="button"
                className={vampMode === "bars" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick("action:set_vamp_mode_bars", () =>
                    onVampModeChange("bars"),
                  )
                }
              >
                {t("timelineToolbar.vampBarsOption")}
              </button>
              </MidiMappable>
            </div>
          </ControlGroup>

          <ControlGroup
            title={t("timelineToolbar.markerJumpLabel")}
            summary={jumpSummary}
            open={openGroup === "jump"}
            onToggleOpen={() =>
              setOpenGroup((current) => (current === "jump" ? null : "jump"))
            }
            className="lt-control-group-jump"
            data-lt-tour={TOUR_TARGETS.toolbarMarkerJump}
            details={
              <>
                {globalJumpMode === "after_bars" ? (
                  <label className="lt-stepper-control">
                    <span>{t("timelineToolbar.markerBarsLabel")}</span>
                    <div className="lt-stepper-control-row">
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.markerBarsLabel")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget(
                              "action:decrease_global_jump_bars",
                            );
                            return;
                          }

                          onGlobalJumpBarsChange(
                            Math.max(1, globalJumpBars - 1),
                          );
                        }}
                      >
                        -
                      </button>
                      <NumberInput
                        aria-label={t("timelineToolbar.markerJumpBarsAria")}
                        integer
                        min={1}
                        step={1}
                        value={globalJumpBars}
                        onPointerDown={(event) => {
                          if (!learnModeActive) {
                            return;
                          }

                          event.preventDefault();
                          event.stopPropagation();
                          onMidiLearnTarget("param:global_jump_bars");
                        }}
                        onChange={onGlobalJumpBarsChange}
                      />
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.markerBarsLabel")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget(
                              "action:increase_global_jump_bars",
                            );
                            return;
                          }

                          onGlobalJumpBarsChange(globalJumpBars + 1);
                        }}
                      >
                        +
                      </button>
                    </div>
                  </label>
                ) : null}
                {pendingMarkerJumpLabel ? (
                  <span>{pendingMarkerJumpLabel}</span>
                ) : null}
              </>
            }
          >
            <div
              className="lt-segmented-control"
              role="group"
              aria-label={t("timelineToolbar.markerJumpModeAria")}
            >
              <MidiMappable target="action:set_global_jump_mode_immediate">
              <button
                type="button"
                className={globalJumpMode === "immediate" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_global_jump_mode_immediate",
                    () => onGlobalJumpModeChange("immediate"),
                  )
                }
              >
                {t("transport.jumpMode.immediate")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_global_jump_mode_after_bars">
              <button
                type="button"
                className={globalJumpMode === "after_bars" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_global_jump_mode_after_bars",
                    () => onGlobalJumpModeChange("after_bars"),
                  )
                }
              >
                {t("timelineToolbar.afterBarsOption")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_global_jump_mode_next_marker">
              <button
                type="button"
                className={globalJumpMode === "next_marker" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_global_jump_mode_next_marker",
                    () => onGlobalJumpModeChange("next_marker"),
                  )
                }
              >
                {t("transport.jumpMode.nextMarker")}
              </button>
              </MidiMappable>
              {(["next_section", "next_cue"] as const).map((mode) => (
                <MidiMappable key={mode} target={`action:set_global_jump_mode_${mode}`}>
                <button
                  type="button"
                  className={globalJumpMode === mode ? "is-active" : ""}
                  disabled={controlsDisabled}
                  onClick={() => handleModeButtonClick(`action:set_global_jump_mode_${mode}`, () => onGlobalJumpModeChange(mode))}
                >
                  {t(mode === "next_section" ? "transport.jumpMode.nextSection" : "transport.jumpMode.nextCue")}
                </button>
                </MidiMappable>
              ))}
            </div>
          </ControlGroup>

          <ControlGroup
            title={t("timelineToolbar.songTransitionLabel")}
            summary={songSummary}
            open={openGroup === "song"}
            onToggleOpen={() =>
              setOpenGroup((current) => (current === "song" ? null : "song"))
            }
            className="lt-control-group-song"
            data-lt-tour={TOUR_TARGETS.toolbarSongJump}
            details={
              <>
                {songJumpTrigger === "after_bars" ? (
                  <label className="lt-stepper-control">
                    <span>{t("timelineToolbar.songBarsLabel")}</span>
                    <div className="lt-stepper-control-row">
                      <MidiMappable target="action:decrease_song_jump_bars">
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.songJumpBarsAria")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget("action:decrease_song_jump_bars");
                            return;
                          }

                          onSongJumpBarsChange(Math.max(1, songJumpBars - 1));
                        }}
                      >
                        -
                      </button>
                      </MidiMappable>
                      <NumberInput
                        aria-label={t("timelineToolbar.songJumpBarsAria")}
                        integer
                        min={1}
                        step={1}
                        value={songJumpBars}
                        onPointerDown={(event) => {
                          if (!learnModeActive) {
                            return;
                          }

                          event.preventDefault();
                          event.stopPropagation();
                          onMidiLearnTarget("param:song_jump_bars");
                        }}
                        onChange={onSongJumpBarsChange}
                      />
                      <MidiMappable target="action:increase_song_jump_bars">
                      <button
                        type="button"
                        aria-label={t("timelineToolbar.songJumpBarsAria")}
                        disabled={controlsDisabled}
                        onClick={() => {
                          if (learnModeActive) {
                            onMidiLearnTarget("action:increase_song_jump_bars");
                            return;
                          }

                          onSongJumpBarsChange(songJumpBars + 1);
                        }}
                      >
                        +
                      </button>
                      </MidiMappable>
                    </div>
                  </label>
                ) : null}
              </>
            }
          >
            <div
              className="lt-segmented-control"
              role="group"
              aria-label={t("timelineToolbar.songJumpModeAria")}
            >
              <MidiMappable target="action:set_song_jump_trigger_immediate">
              <button
                type="button"
                className={songJumpTrigger === "immediate" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_jump_trigger_immediate",
                    () => onSongJumpTriggerChange("immediate"),
                  )
                }
              >
                {t("transport.jumpMode.immediate")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_song_jump_trigger_region_end">
              <button
                type="button"
                className={songJumpTrigger === "region_end" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_jump_trigger_region_end",
                    () => onSongJumpTriggerChange("region_end"),
                  )
                }
              >
                {t("transport.jumpMode.regionEnd")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_song_jump_trigger_after_bars">
              <button
                type="button"
                className={songJumpTrigger === "after_bars" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_jump_trigger_after_bars",
                    () => onSongJumpTriggerChange("after_bars"),
                  )
                }
              >
                {t("timelineToolbar.afterBarsOption")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_song_jump_trigger_next_marker">
              <button
                type="button"
                className={songJumpTrigger === "next_marker" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_jump_trigger_next_marker",
                    () => onSongJumpTriggerChange("next_marker"),
                  )
                }
              >
                {t("transport.jumpMode.nextMarker")}
              </button>
              </MidiMappable>
              {(["next_section", "next_cue"] as const).map((mode) => (
                <MidiMappable key={mode} target={`action:set_song_jump_trigger_${mode}`}>
                <button
                  type="button"
                  className={songJumpTrigger === mode ? "is-active" : ""}
                  disabled={controlsDisabled}
                  onClick={() => handleModeButtonClick(`action:set_song_jump_trigger_${mode}`, () => onSongJumpTriggerChange(mode))}
                >
                  {t(mode === "next_section" ? "transport.jumpMode.nextSection" : "transport.jumpMode.nextCue")}
                </button>
                </MidiMappable>
              ))}
            </div>
            <div className="lt-segmented-control lt-song-transition-row">
              <MidiMappable target="action:set_song_transition_instant">
              <button
                type="button"
                className={songTransitionMode === "instant" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_transition_instant",
                    () => onSongTransitionModeChange("instant"),
                  )
                }
              >
                {t("timelineToolbar.songTransitionInstant")}
              </button>
              </MidiMappable>
              <MidiMappable target="action:set_song_transition_fade_out">
              <button
                type="button"
                className={songTransitionMode === "fade_out" ? "is-active" : ""}
                disabled={controlsDisabled}
                onClick={() =>
                  handleModeButtonClick(
                    "action:set_song_transition_fade_out",
                    () => onSongTransitionModeChange("fade_out"),
                  )
                }
              >
                {t("timelineToolbar.songTransitionFadeOut")}
              </button>
              </MidiMappable>
            </div>
          </ControlGroup>

          {/* The Master gain control is hidden in compact view because
              each song column already exposes its own master fader at
              the top, making the toolbar control redundant. The Region
              transposition + Warp groups stay visible — those have no
              equivalent on the compact column header. */}
          {viewMode === "daw" ? (
          <ControlGroup
            title="Master"
            summary={masterSummary}
            open={openGroup === "master"}
            onToggleOpen={() =>
              setOpenGroup((current) =>
                current === "master" ? null : "master",
              )
            }
            className="lt-control-group-master"
            data-lt-tour={TOUR_TARGETS.toolbarMaster}
            details={
              selectedRegion ? (
                <div className="lt-stepper-control-row lt-master-gain-row">
                  <RegionMasterFader
                    regionId={selectedRegion.id}
                    masterGain={masterGain}
                    disabled={masterControlsDisabled}
                    onChange={onSelectedRegionMasterGainChange}
                    onCommit={onSelectedRegionMasterGainCommit}
                  />
                  <button
                    type="button"
                    aria-label="Reset master gain to unity"
                    disabled={masterControlsDisabled}
                    onClick={() => onSelectedRegionMasterGainChange(1.0)}
                  >
                    0 dB
                  </button>
                  <SongMasterEqButton
                    regionId={selectedRegion.id}
                    disabled={masterControlsDisabled}
                  />
                </div>
              ) : (
                <span>{t("timelineToolbar.regionMasterNoSelection")}</span>
              )
            }
          />
          ) : null}

          <ControlGroup
            title={t("timelineToolbar.regionTransposeLabel")}
            summary={regionSummary}
            open={openGroup === "region"}
            onToggleOpen={() =>
              setOpenGroup((current) =>
                current === "region" ? null : "region",
              )
            }
            className="lt-control-group-region"
            data-lt-tour={TOUR_TARGETS.toolbarTranspose}
            details={
              selectedRegion ? (
                <label className="lt-stepper-control">
                  <span>{t("timelineToolbar.regionTransposeLabel")}</span>
                  <div className="lt-stepper-control-row">
                    <button
                      type="button"
                      aria-label={t("timelineToolbar.regionTransposeDownAria")}
                      disabled={regionControlsDisabled}
                      onClick={() => {
                        onSelectedRegionTransposeChange(
                          Math.max(-12, shownTranspose - 1),
                        );
                      }}
                    >
                      -
                    </button>
                    <NumberInput
                      aria-label={t("timelineToolbar.regionTransposeAria")}
                      integer
                      min={-12}
                      max={12}
                      step={1}
                      value={shownTranspose}
                      disabled={regionControlsDisabled}
                      onChange={onSelectedRegionTransposeChange}
                    />
                    <button
                      type="button"
                      aria-label={t("timelineToolbar.regionTransposeUpAria")}
                      disabled={regionControlsDisabled}
                      onClick={() => {
                        onSelectedRegionTransposeChange(
                          Math.min(12, shownTranspose + 1),
                        );
                      }}
                    >
                      +
                    </button>
                  </div>
                  <PendingPitchApplyBar regionId={selectedRegion.id} />
                </label>
              ) : (
                <span>{t("timelineToolbar.regionTransposeNoSelection")}</span>
              )
            }
          />

          <ControlGroup
            title={t(autoWarp ? "setlistView.edit.tempoSection" : "timelineToolbar.regionWarpLabel")}
            summary={warpSummary}
            open={openGroup === "warp"}
            onToggleOpen={() =>
              setOpenGroup((current) => (current === "warp" ? null : "warp"))
            }
            className="lt-control-group-warp"
            data-lt-tour={TOUR_TARGETS.toolbarWarp}
            details={
              selectedRegion ? (
                <div className="lt-warp-panel">
                  {!autoWarp ? <div className="lt-warp-panel-section">
                    <span className="lt-warp-panel-label">Warp</span>
                    <div className="lt-warp-panel-row">
                      <button
                        type="button"
                        className={`lt-warp-toggle ${warpEnabled ? "is-active" : ""}`}
                        aria-label={t("timelineToolbar.regionWarpToggleAria")}
                        aria-pressed={warpEnabled}
                        disabled={warpControlsDisabled}
                        onClick={() => onSelectedRegionWarpToggle(!warpEnabled)}
                      >
                        {warpEnabled
                          ? t("timelineToolbar.regionWarpToggleOn")
                          : t("timelineToolbar.regionWarpToggleOff")}
                      </button>
                      <small className="lt-warp-semantics-hint">
                        {warpEnabled
                          ? t("timelineToolbar.regionWarpSemanticsOn")
                          : t("timelineToolbar.regionWarpSemanticsOff")}
                      </small>
                    </div>
                  </div> : null}
                  <RegionTempoControl
                    key={selectedRegion.id}
                    currentBpm={pendingPitch.bpm ?? selectedRegionEffectiveBpm}
                    originalBpm={
                      warpEnabled && warpSourceBpm
                        ? warpSourceBpm
                        : selectedRegionEffectiveBpm
                    }
                    disabled={warpControlsDisabled}
                    onChange={(bpm) =>
                      onSelectedRegionTempoChange(selectedRegion, bpm)
                    }
                  />
                  <PendingPitchApplyBar regionId={selectedRegion.id} />
                </div>
              ) : (
                <span>{t("timelineToolbar.regionWarpNoSelection")}</span>
              )
            }
          />

          {isMobileApp ? null : cancelJumpButton}
        </div>
        <div className="lt-timeline-stats">
          <span>{t("timelineToolbar.tracksCount", { count: trackCount })}</span>
          <span>{t("timelineToolbar.clipsCount", { count: clipCount })}</span>
          <span>
            {t("timelineToolbar.markersCount", { count: markerCount })}
          </span>
        </div>
      </div>
    </div>
  );
}
