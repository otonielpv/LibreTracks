import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  AUX_FADER_SCALE,
  formatGainDb,
  gainToPosition,
  positionToGain,
} from "@libretracks/shared/faderScale";

import {
  getPadsCatalog,
  type AppSettings,
  type AutomationActionSummary,
  type AutomationJumpTargetSummary,
  type LeadTime,
  type MixSceneMode,
  type PadCatalogEntry,
  type SongView,
  type TrackEq,
} from "../desktopApi";
import { defaultTrackEq } from "@libretracks/shared/eq/trackEqModel";
import { SongVolumeActionEditor } from "./SongVolumeActionEditor";
import { VampActionEditor, isValidVampAction } from "./VampActionEditor";
import { TrackEqActionEditor } from "./TrackEqActionEditor";
import { formatClock, formatCompactTime } from "../helpers";
import { duplicateMarkerNames, groupMarkersBySong } from "./jumpTargetGroups";
import {
  defaultTrackIdAt,
  groupTracksBySong,
  type TrackSongGroup,
} from "./trackSongGroups";
import { useDismissOnBack } from "../mobile/backNavigation";
import { LeadTimeField } from "./LeadTimeField";
import { FoldAllButtons } from "./FoldAllButtons";
import { normalizeLead } from "./leadTime";
import { cueFoldKey, foldsFor, rememberFolds } from "./editorFolds";
import {
  MetronomeActionEditor,
  VoiceGuideActionEditor,
  isValidMetronomeAction,
  isValidVoiceGuideAction,
} from "./ClickGuideActionEditors";
import { NumberInput } from "../../../shared/NumberInput";

/**
 * What the modal is operating on. `cueId`/`name` are present when editing an
 * existing cue. `actions` seeds the editable job list.
 */
export type AutomationCueDraft = {
  atSeconds: number;
  cueId: string | null;
  name: string | null;
  /** Max times the cue fires per session; null = unlimited. */
  maxRuns: number | null;
  actions: AutomationActionSummary[];
  /** Fire the actions this long before the section starts (plan lead-time). */
  lead?: LeadTime | null;
};

type AutomationCueModalProps = {
  draft: AutomationCueDraft | null;
  song: SongView | null;
  appSettings: AppSettings;
  padRouteOptions: Array<{ value: string; label: string }>;
  onCancel: () => void;
  onConfirm: (result: {
    actions: AutomationActionSummary[];
    maxRuns: number | null;
    lead: LeadTime | null;
  }) => void;
};

const FRAME_OPTION = "__frame__";

const ACTION_LABEL_KEYS: Record<AutomationActionSummary["type"], string> = {
  jump: "transport.automation.actionJump",
  setTrackMute: "transport.automation.actionMute",
  setTrackSolo: "transport.automation.actionSolo",
  setTrackMix: "transport.automation.actionMix",
  setTrackEq: "transport.automation.actionEq",
  setTrackEqEnabled: "transport.automation.actionEqEnabled",
  setSongVolume: "transport.automation.actionSongVolume",
  applyScene: "transport.automation.actionScene",
  setPad: "transport.automation.actionPad",
  setMetronome: "transport.automation.actionMetronome",
  setVoiceGuide: "transport.automation.actionVoiceGuide",
  startVamp: "transport.automation.actionVamp",
  wait: "transport.automation.actionWait",
};

function encodeTarget(target: AutomationJumpTargetSummary): string {
  if (target.kind === "region") return `region:${target.regionId}`;
  if (target.kind === "marker") return `marker:${target.markerId}`;
  return FRAME_OPTION;
}

function decodeTarget(
  value: string,
  frameSeconds: number,
): AutomationJumpTargetSummary | null {
  if (value === FRAME_OPTION) {
    return Number.isFinite(frameSeconds) && frameSeconds >= 0
      ? { kind: "frame", seconds: frameSeconds }
      : null;
  }
  if (value.startsWith("region:")) {
    return { kind: "region", regionId: value.slice("region:".length) };
  }
  if (value.startsWith("marker:")) {
    return { kind: "marker", markerId: value.slice("marker:".length) };
  }
  return null;
}

/** The volume the song at `seconds` has now: what a new cue starts from. */
function songVolumeAt(song: SongView | null, seconds: number): number {
  // Inside a crossfade two songs share the spot: the one coming in counts.
  const region = song?.regions
    .filter((candidate) => seconds >= candidate.startSeconds && seconds < candidate.endSeconds)
    .pop();
  return region?.master?.gain ?? 1;
}

/** A fresh action of the given type, seeded with sensible defaults. */
function makeAction(
  type: AutomationActionSummary["type"],
  song: SongView | null,
  appSettings: AppSettings,
  atSeconds: number,
): AutomationActionSummary {
  // La pista de la canción donde está el cue, no la primera de la sesión: con
  // varias canciones, la primera de la sesión casi nunca es la que se quiere.
  const firstTrack = defaultTrackIdAt(song, atSeconds);
  const firstScene = song?.mixScenes?.[0]?.id ?? "";
  switch (type) {
    case "jump": {
      const region = song?.regions?.[0];
      const marker = song?.sectionMarkers?.[0];
      const target: AutomationJumpTargetSummary = region
        ? { kind: "region", regionId: region.id }
        : marker
          ? { kind: "marker", markerId: marker.id }
          : { kind: "frame", seconds: 0 };
      return { type: "jump", target, transition: { mode: "instant" } };
    }
    case "setTrackMute":
      return { type: "setTrackMute", trackId: firstTrack, muted: true };
    case "setTrackSolo":
      return { type: "setTrackSolo", trackId: firstTrack, solo: true };
    case "setTrackMix":
      return { type: "setTrackMix", trackId: firstTrack, volume: 1, pan: 0 };
    case "setTrackEq": {
      // Parte de la curva que la pista tiene ahora: lo normal es retocarla.
      const audio =
        song?.tracks.find((track) => track.id === firstTrack && track.kind === "audio") ??
        song?.tracks.find((track) => track.kind === "audio");
      return {
        type: "setTrackEq",
        trackId: audio?.id ?? firstTrack,
        eq: audio?.eq ?? defaultTrackEq(),
      };
    }
    case "setTrackEqEnabled":
      return { type: "setTrackEqEnabled", trackId: firstTrack, enabled: false };
    case "setSongVolume":
      return { type: "setSongVolume", volume: songVolumeAt(song, atSeconds) };
    case "applyScene":
      return { type: "applyScene", sceneId: firstScene };
    case "setPad":
      return {
        type: "setPad",
        enabled: appSettings.padEnabled,
        padId: appSettings.padId,
        padKey: appSettings.padKey,
        volume: appSettings.padVolume,
        output: appSettings.padOutput,
      };
    // Seeded with the switch flipped from how it is now: the usual cue is
    // "click off for the intro" / "guide on from here", and the rest stays
    // "unchanged" until the user picks it.
    case "setMetronome":
      return { type: "setMetronome", enabled: !appSettings.metronomeEnabled };
    case "setVoiceGuide":
      return { type: "setVoiceGuide", enabled: !appSettings.voiceGuideEnabled };
    case "startVamp":
      return { type: "startVamp" };
    case "wait":
      return { type: "wait", durationSeconds: 1 };
  }
}

/**
 * Visual editor for a cue's job: an ordered list of actions (jump, mute, solo,
 * mix, apply-scene, wait) with add/remove/reorder. A jump, if present, is forced
 * to the last position (it's the job's culmination).
 */
export function AutomationCueModal({
  draft,
  song,
  appSettings,
  padRouteOptions,
  onCancel,
  onConfirm,
}: AutomationCueModalProps) {
  // En Android, atras cierra este overlay en vez de salir de la aplicacion.
  useDismissOnBack(onCancel, draft != null);
  const { t } = useTranslation();
  const [actions, setActions] = useState<AutomationActionSummary[]>(
    () => draft?.actions ?? [],
  );
  // null = unlimited (∞). When limited, the numeric value (≥1).
  const [lead, setLead] = useState<LeadTime | null>(() => normalizeLead(draft?.lead));
  const [maxRuns, setMaxRuns] = useState<number | null>(
    () => draft?.maxRuns ?? null,
  );
  const [installedPads, setInstalledPads] = useState<PadCatalogEntry[]>([]);
  // Collapsed rows are tracked by index, not id: an action has no stable id.
  // Reordering therefore keeps the *position* folded rather than the action,
  // which is the lesser evil versus minting ids just for this.
  // Folded rows survive closing the editor (editorFolds.ts).
  const [collapsed, setCollapsed] = useState<Set<number>>(
    () => new Set(Array.from(foldsFor(cueFoldKey(draft?.cueId ?? null)), Number)),
  );
  useEffect(() => {
    if (draft) rememberFolds(cueFoldKey(draft.cueId), collapsed);
  }, [collapsed, draft]);

  useEffect(() => {
    let cancelled = false;
    void getPadsCatalog().then((catalog) => {
      if (!cancelled) setInstalledPads(catalog.pads.filter((pad) => pad.installed));
    }).catch(() => {});
    return () => { cancelled = true; };
  }, []);

  if (!draft) {
    return null;
  }

  const regions = song?.regions ?? [];
  const markers = song?.sectionMarkers ?? [];
  const trackGroups = groupTracksBySong(song);
  const scenes = song?.mixScenes ?? [];
  const isEditing = draft.cueId !== null;

  // Keep the jump (if any) last after every mutation.
  const normalize = (next: AutomationActionSummary[]) => {
    const jumps = next.filter((a) => a.type === "jump");
    const rest = next.filter((a) => a.type !== "jump");
    return [...rest, ...jumps];
  };

  const updateAt = (index: number, action: AutomationActionSummary) => {
    setActions((prev) => {
      const next = [...prev];
      next[index] = action;
      return normalize(next);
    });
  };

  const removeAt = (index: number) =>
    setActions((prev) => prev.filter((_, i) => i !== index));

  const toggleCollapsed = (index: number) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });

  const move = (index: number, delta: number) =>
    setActions((prev) => {
      const target = index + delta;
      if (target < 0 || target >= prev.length) return prev;
      const next = [...prev];
      [next[index], next[target]] = [next[target], next[index]];
      return normalize(next);
    });

  const addAction = (type: AutomationActionSummary["type"]) =>
    setActions((prev) => normalize([...prev, makeAction(type, song, appSettings, draft.atSeconds)]));

  const hasJump = actions.some((a) => a.type === "jump");
  const hasVamp = actions.some((a) => a.type === "startVamp");
  // Highest index a non-jump row may move down to: the slot just above the
  // pinned jump (or the last row when there's no jump).
  const lastMovableIndex = hasJump ? actions.length - 2 : actions.length - 1;

  const canConfirm = actions.length > 0 && validateActions(actions);

  return (
    <div className="lt-modal-backdrop" onClick={onCancel}>
      <section
        className="lt-settings-modal lt-automation-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="lt-automation-modal-title"
        onClick={(event) => event.stopPropagation()}
      >
        <header className="lt-settings-modal-header">
          <div>
            <span className="lt-settings-modal-eyebrow">
              {t("transport.automation.modalEyebrow")}
            </span>
            <h2 id="lt-automation-modal-title">
              {t(
                isEditing
                  ? "transport.automation.modalEditTitle"
                  : "transport.automation.modalNewTitle",
              )}
            </h2>
            <p>
              {t("transport.automation.modalAtTime", {
                time: formatClock(draft.atSeconds),
              })}
            </p>
          </div>
        </header>

        <div className="lt-settings-modal-body lt-automation-actions-body">
          <FoldAllButtons
            total={actions.length}
            folded={actions.filter((_, index) => collapsed.has(index)).length}
            onCollapseAll={() => setCollapsed(new Set(actions.map((_, index) => index)))}
            onExpandAll={() => setCollapsed(new Set())}
          />
          {actions.length === 0 ? (
            <p className="lt-automation-empty">
              {t("transport.automation.modalEmpty")}
            </p>
          ) : (
            actions.map((action, index) => (
              <div className="lt-automation-action-row" key={index}>
                <div className="lt-automation-action-head">
                  {/* The whole strip toggles the row, so a long job can be
                      folded down to one line per action. */}
                  <button
                    type="button"
                    className="lt-midi-event-toggle"
                    aria-expanded={!collapsed.has(index)}
                    onClick={() => toggleCollapsed(index)}
                  >
                    <span className="lt-midi-event-caret">
                      {collapsed.has(index) ? "▸" : "▾"}
                    </span>
                    <span className="lt-automation-action-kind">
                      {t(ACTION_LABEL_KEYS[action.type] ?? "transport.automation.actionUnknown")}
                    </span>
                  </button>
                  <div className="lt-automation-action-tools">
                    {/* The jump is pinned last, so it can't be reordered, and
                        no action can move below it. */}
                    {action.type !== "jump" ? (
                      <>
                        <button
                          type="button"
                          aria-label={t("transport.automation.moveUp")}
                          disabled={index === 0}
                          onClick={() => move(index, -1)}
                        >
                          ↑
                        </button>
                        <button
                          type="button"
                          aria-label={t("transport.automation.moveDown")}
                          disabled={index >= lastMovableIndex}
                          onClick={() => move(index, 1)}
                        >
                          ↓
                        </button>
                      </>
                    ) : null}
                    <button
                      type="button"
                      aria-label={t("transport.automation.removeAction")}
                      onClick={() => removeAt(index)}
                    >
                      ✕
                    </button>
                  </div>
                </div>
                {collapsed.has(index) ? null : (
                <ActionEditor
                  action={action}
                  regions={regions}
                  markers={markers}
                  trackGroups={trackGroups}
                  scenes={scenes}
                  installedPads={installedPads}
                  padRouteOptions={padRouteOptions}
                  trackEqOf={(trackId) =>
                    song?.tracks.find((track) => track.id === trackId)?.eq ?? null
                  }
                  t={t}
                  onChange={(next) => updateAt(index, next)}
                />
                )}
              </div>
            ))
          )}

          <div className="lt-automation-add-row">
            <span className="lt-settings-field-label">
              {t("transport.automation.addAction")}
            </span>
            <div className="lt-automation-add-buttons">
              {(
                [
                  "jump",
                  "setTrackMute",
                  "setTrackSolo",
                  "setTrackMix",
                  "setTrackEq",
                  "setTrackEqEnabled",
                  "setSongVolume",
                  "startVamp",
                  "applyScene",
                  "setPad",
                  "setMetronome",
                  "setVoiceGuide",
                  "wait",
                ] as AutomationActionSummary["type"][]
              ).map((type) => (
                <button
                  key={type}
                  type="button"
                  className="lt-secondary-button"
                  // Only one jump per cue, and looping a section and
                  // jumping away from it cannot go together.
                  disabled={
                    (type === "jump" || type === "startVamp") && (hasJump || hasVamp)
                  }
                  onClick={() => addAction(type)}
                >
                  {t(ACTION_LABEL_KEYS[type])}
                </button>
              ))}
            </div>
          </div>

          {/* Repeat limit: bound how many times the cue fires per session, so a
              "jump back" loop runs only N times and then passes through. */}
          <div className="lt-automation-runs-row">
            <label className="lt-scene-override-toggle">
              <input
                type="checkbox"
                checked={maxRuns != null}
                onChange={(event) =>
                  setMaxRuns(event.target.checked ? 1 : null)
                }
              />
              {t("transport.automation.limitRuns")}
            </label>
            {maxRuns != null ? (
              <label className="lt-settings-field lt-automation-runs-field">
                <span className="lt-settings-field-label">
                  {t("transport.automation.runsCount")}
                </span>
                <NumberInput
                  integer
                  min={1}
                  step={1}
                  value={maxRuns}
                  onChange={setMaxRuns}
                />
              </label>
            ) : (
              <span className="lt-automation-runs-hint">
                {t("transport.automation.unlimited")}
              </span>
            )}
          </div>

          {/* A vamp starts on its section, never ahead of it. */}
          {hasVamp ? null : (
            <LeadTimeField value={lead} onChange={setLead} hasJump={hasJump} />
          )}
        </div>

        <div className="lt-inline-actions lt-automation-modal-actions">
          <button
            type="button"
            className="lt-secondary-button"
            onClick={onCancel}
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            className="is-primary"
            disabled={!canConfirm}
            onClick={() =>
              onConfirm({
                actions: normalize(actions),
                maxRuns,
                lead: hasVamp ? null : normalizeLead(lead),
              })
            }
          >
            {t(isEditing ? "common.save" : "common.create")}
          </button>
        </div>
      </section>
    </div>
  );
}

/** Client-side guard mirroring the backend: ids set, numbers finite. */
function validateActions(actions: AutomationActionSummary[]): boolean {
  return actions.every((action) => {
    switch (action.type) {
      case "jump":
        return (
          (action.target.kind !== "frame" || action.target.seconds >= 0) &&
          (action.transition.mode !== "fade_out" ||
            (action.transition.durationSeconds ?? 0) >= 0)
        );
      case "setTrackMute":
      case "setTrackSolo":
        return action.trackId !== "";
      case "setTrackMix":
        return action.trackId !== "";
      case "setTrackEq":
        return (
          action.trackId !== "" &&
          (action.rampSeconds == null ||
            (Number.isFinite(action.rampSeconds) && action.rampSeconds >= 0))
        );
      case "setTrackEqEnabled":
        return action.trackId !== "";
      case "setSongVolume":
        return Number.isFinite(action.volume) && action.volume >= 0 && action.volume <= 10;
      case "applyScene":
        return action.sceneId !== "";
      case "setPad":
        return action.padId.trim() !== "" &&
          Number.isInteger(action.padKey) && action.padKey >= 0 && action.padKey <= 11 &&
          Number.isFinite(action.volume) && action.volume >= 0 && action.volume <= 10 &&
          action.output.trim() !== "";
      case "setMetronome":
        return isValidMetronomeAction(action);
      case "setVoiceGuide":
        return isValidVoiceGuideAction(action);
      case "startVamp":
        return isValidVampAction(action);
      case "wait":
        return Number.isFinite(action.durationSeconds) &&
          action.durationSeconds >= 0;
      // An action from a newer version goes back as it came.
      default:
        return true;
    }
  });
}

type EditorProps = {
  action: AutomationActionSummary;
  regions: SongView["regions"];
  markers: SongView["sectionMarkers"];
  trackGroups: TrackSongGroup[];
  scenes: NonNullable<SongView["mixScenes"]>;
  installedPads: PadCatalogEntry[];
  padRouteOptions: Array<{ value: string; label: string }>;
  /** El EQ que tiene ahora una pista (para «curva actual»). */
  trackEqOf?: (trackId: string) => TrackEq | null;
  t: (key: string, options?: Record<string, unknown>) => string;
  onChange: (next: AutomationActionSummary) => void;
};

function ActionEditor({
  action,
  regions,
  markers,
  trackGroups,
  scenes,
  installedPads,
  padRouteOptions,
  trackEqOf,
  t,
  onChange,
}: EditorProps) {
  if (action.type === "setTrackEq" || action.type === "setTrackEqEnabled") {
    return (
      <TrackEqActionEditor
        action={action}
        trackSelect={
          <TrackSelect
            trackGroups={trackGroups}
            value={action.trackId}
            t={t}
            onChange={(trackId) => onChange({ ...action, trackId })}
          />
        }
        trackEqOf={trackEqOf}
        t={t}
        onChange={onChange}
      />
    );
  }
  if (action.type === "jump") {
    const value = encodeTarget(action.target);
    const frameSeconds =
      action.target.kind === "frame" ? action.target.seconds : 0;
    return (
      <div className="lt-automation-action-fields">
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.destination")}
          </span>
          <select
            value={value}
            onChange={(event) => {
              const target = decodeTarget(event.target.value, frameSeconds);
              if (target) onChange({ ...action, target });
            }}
          >
            {regions.length > 0 ? (
              <optgroup label={t("transport.automation.destinationSongs")}>
                {regions.map((r) => (
                  <option key={r.id} value={`region:${r.id}`}>
                    {r.name}
                  </option>
                ))}
              </optgroup>
            ) : null}
            {groupMarkersBySong(regions, markers).map((group) => {
              const duplicated = duplicateMarkerNames(group.markers);
              return (
                <optgroup
                  key={group.region?.id ?? "__no_song__"}
                  label={
                    group.region
                      ? t("transport.automation.destinationMarkersOf", {
                          song: group.region.name,
                        })
                      : t("transport.automation.destinationMarkersNoSong")
                  }
                >
                  {group.markers.map((m) => (
                    <option key={m.id} value={`marker:${m.id}`}>
                      {duplicated.has(m.name)
                        ? `${m.name} (${formatCompactTime(m.startSeconds)})`
                        : m.name}
                    </option>
                  ))}
                </optgroup>
              );
            })}
            <optgroup label={t("transport.automation.destinationOther")}>
              <option value={FRAME_OPTION}>
                {t("transport.automation.exactPosition")}
              </option>
            </optgroup>
          </select>
        </label>
        {value === FRAME_OPTION ? (
          <label className="lt-settings-field">
            <span className="lt-settings-field-label">
              {t("transport.automation.seconds")}
            </span>
            <NumberInput
              min={0}
              step={0.1}
              value={frameSeconds}
              onChange={(seconds) =>
                onChange({
                  ...action,
                  target: { kind: "frame", seconds },
                })
              }
            />
          </label>
        ) : null}
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.fadeOutSeconds")}
          </span>
          <small className="lt-settings-field-hint">
            {t("transport.automation.instantHint")}
          </small>
          <NumberInput
            min={0}
            step={0.1}
            value={action.transition.durationSeconds ?? 0}
            onChange={(seconds) => {
              onChange({
                ...action,
                transition:
                  seconds > 0
                    ? { mode: "fade_out", durationSeconds: seconds }
                    : { mode: "instant" },
              });
            }}
          />
        </label>
      </div>
    );
  }

  if (action.type === "setTrackMute" || action.type === "setTrackSolo") {
    const isMute = action.type === "setTrackMute";
    const checked = isMute
      ? (action as { muted: boolean }).muted
      : (action as { solo: boolean }).solo;
    return (
      <div className="lt-automation-action-fields">
        <TrackSelect
          trackGroups={trackGroups}
          value={action.trackId}
          t={t}
          onChange={(trackId) => onChange({ ...action, trackId })}
        />
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t(
              isMute
                ? "transport.automation.muteLabel"
                : "transport.automation.cueSolo",
            )}
          </span>
          <select
            value={checked ? "on" : "off"}
            onChange={(event) =>
              onChange(
                isMute
                  ? { ...action, muted: event.target.value === "on" }
                  : { ...action, solo: event.target.value === "on" },
              )
            }
          >
            <option value="on">{t("transport.automation.enableOption")}</option>
            <option value="off">
              {t("transport.automation.disableOption")}
            </option>
          </select>
        </label>
      </div>
    );
  }

  if (action.type === "setTrackMix") {
    return (
      <div className="lt-automation-action-fields">
        <TrackSelect
          trackGroups={trackGroups}
          value={action.trackId}
          t={t}
          onChange={(trackId) => onChange({ ...action, trackId })}
        />
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.volumeLabel")}
          </span>
          <NumberInput
            min={0}
            max={100}
            step={1}
            // Stored 0–1; shown as 0–100.
            value={Math.round((action.volume ?? 1) * 100)}
            onChange={(next) => onChange({ ...action, volume: next / 100 })}
          />
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.panLabel")}
          </span>
          <NumberInput
            min={-100}
            max={100}
            step={1}
            // Stored −1..1; shown as −100 (L) .. 100 (R).
            value={Math.round((action.pan ?? 0) * 100)}
            onChange={(next) => onChange({ ...action, pan: next / 100 })}
          />
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.smoothingSeconds")}
          </span>
          <small className="lt-settings-field-hint">
            {t("transport.automation.immediateHint")}
          </small>
          <NumberInput
            min={0}
            step={0.1}
            value={action.rampSeconds ?? 0}
            onChange={(seconds) => {
              onChange({
                ...action,
                rampSeconds: seconds > 0 ? seconds : null,
              });
            }}
          />
        </label>
      </div>
    );
  }

  if (action.type === "setSongVolume") {
    return <SongVolumeActionEditor action={action} t={t} onChange={onChange} />;
  }

  if (action.type === "startVamp") {
    return <VampActionEditor action={action} t={t} onChange={onChange} />;
  }

  if (action.type === "applyScene") {
    return (
      <div className="lt-automation-action-fields">
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.sceneLabel")}
          </span>
          <select
            value={action.sceneId}
            onChange={(event) =>
              onChange({ ...action, sceneId: event.target.value })
            }
          >
            <option value="" disabled>
              {t(
                scenes.length
                  ? "transport.automation.chooseScene"
                  : "transport.automation.noScenes",
              )}
            </option>
            {scenes.map((scene) => (
              <option key={scene.id} value={scene.id}>
                {scene.name}
              </option>
            ))}
          </select>
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.sceneMode")}
          </span>
          <select
            value={action.mode ?? "apply"}
            onChange={(event) =>
              onChange({
                ...action,
                mode: event.target.value as MixSceneMode,
              })
            }
          >
            <option value="apply">{t("transport.automation.sceneModeApply")}</option>
            <option value="toggle">{t("transport.automation.sceneModeToggle")}</option>
            <option value="restore">{t("transport.automation.sceneModeRestore")}</option>
          </select>
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.smoothingSeconds")}
          </span>
          <small className="lt-settings-field-hint">
            {t("transport.automation.immediateHint")}
          </small>
          <NumberInput
            min={0}
            step={0.1}
            value={action.rampSeconds ?? 0}
            onChange={(seconds) => {
              onChange({
                ...action,
                rampSeconds: seconds > 0 ? seconds : null,
              });
            }}
          />
        </label>
      </div>
    );
  }

  if (action.type === "setPad") {
    const selectedPadMissing = action.padId !== "" &&
      !installedPads.some((pad) => pad.id === action.padId);
    const keyLabels = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
    return (
      <div className="lt-automation-action-fields">
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.padState")}
          </span>
          <select
            value={action.enabled ? "on" : "off"}
            onChange={(event) => onChange({ ...action, enabled: event.target.value === "on" })}
          >
            <option value="on">{t("transport.automation.enableOption")}</option>
            <option value="off">{t("transport.automation.disableOption")}</option>
          </select>
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.padPack")}
          </span>
          <select value={action.padId} onChange={(event) => onChange({ ...action, padId: event.target.value })}>
            <option value="" disabled>{t("transport.automation.choosePadPack")}</option>
            {selectedPadMissing ? <option value={action.padId}>{action.padId}</option> : null}
            {installedPads.map((pad) => <option key={pad.id} value={pad.id}>{pad.name}</option>)}
          </select>
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.padKey")}
          </span>
          <select value={action.padKey} onChange={(event) => onChange({ ...action, padKey: Number(event.target.value) })}>
            {keyLabels.map((key, index) => <option key={key} value={index}>{key}</option>)}
          </select>
        </label>
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">
            {t("transport.automation.padRouting")}
          </span>
          <select value={action.output} onChange={(event) => onChange({ ...action, output: event.target.value })}>
            {padRouteOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
          </select>
        </label>
        <label className="lt-settings-field lt-automation-pad-volume">
          <span className="lt-settings-field-label">
            {t("transport.automation.padVolume")}: {formatGainDb(action.volume)}
          </span>
          <input
            className="lt-range-input lt-fader is-volume"
            type="range"
            min={0}
            max={1}
            step={0.001}
            value={gainToPosition(action.volume, AUX_FADER_SCALE)}
            onChange={(event) => onChange({
              ...action,
              volume: positionToGain(Number(event.target.value), AUX_FADER_SCALE),
            })}
          />
        </label>
        {/* Ambos fades siempre: la entrada suave aplica cuando este cue activa
            el pad; la salida suave, cuando lo desactiva o cambia de nota/pack
            (el swap del pad saliente usa el fade-out). Mostrarlos siempre evita
            ocultar una opción válida según el estado momentáneo del cue. */}
        <PadCueFadeField
          action={action}
          field="fadeInSeconds"
          label={t("transport.automation.padFadeIn", {
            defaultValue: "Entrada suave (s)",
          })}
          onChange={onChange}
        />
        <PadCueFadeField
          action={action}
          field="fadeOutSeconds"
          label={t("transport.automation.padFadeOut", {
            defaultValue: "Salida suave (s)",
          })}
          onChange={onChange}
        />
      </div>
    );
  }

  if (action.type === "setMetronome") {
    return (
      <MetronomeActionEditor
        action={action}
        routeOptions={padRouteOptions}
        t={t}
        onChange={onChange}
      />
    );
  }

  if (action.type === "setVoiceGuide") {
    return (
      <VoiceGuideActionEditor
        action={action}
        routeOptions={padRouteOptions}
        t={t}
        onChange={onChange}
      />
    );
  }

  if (action.type !== "wait") {
    return (
      <small className="lt-settings-field-hint">
        {t("transport.automation.actionUnknownHint")}
      </small>
    );
  }

  return (
    <div className="lt-automation-action-fields">
      <label className="lt-settings-field">
        <span className="lt-settings-field-label">
          {t("transport.automation.waitSeconds")}
        </span>
        <NumberInput
          min={0}
          step={0.1}
          value={action.durationSeconds}
          onChange={(durationSeconds) => onChange({ ...action, durationSeconds })}
        />
      </label>
    </div>
  );
}

// Per-cue soft entrance/exit control. A checkbox arms the fade (defaulting to
// 2 s) plus a number input for its duration; unchecking clears it to 0 (= no
// fade / instant). `field` selects fadeInSeconds (enable cues) or fadeOutSeconds
// (disable cues) on the setPad action.
type SetPadAction = Extract<AutomationActionSummary, { type: "setPad" }>;

const PAD_CUE_FADE_DEFAULT = 2;

function PadCueFadeField({
  action,
  field,
  label,
  onChange,
}: {
  action: SetPadAction;
  field: "fadeInSeconds" | "fadeOutSeconds";
  label: string;
  onChange: (next: AutomationActionSummary) => void;
}) {
  const seconds = action[field] ?? 0;
  const enabled = seconds > 0;
  return (
    <label className="lt-settings-field lt-automation-pad-fade">
      <span className="lt-settings-field-label">
        <input
          type="checkbox"
          checked={enabled}
          onChange={(event) =>
            onChange({
              ...action,
              [field]: event.target.checked ? PAD_CUE_FADE_DEFAULT : 0,
            })
          }
        />
        {label}
      </span>
      {enabled ? (
        <NumberInput
          min={0.1}
          max={30}
          step={0.1}
          value={seconds}
          onChange={(next) => onChange({ ...action, [field]: next })}
        />
      ) : null}
    </label>
  );
}

function TrackSelect({
  trackGroups,
  value,
  t,
  onChange,
}: {
  trackGroups: TrackSongGroup[];
  value: string;
  t: (key: string, options?: Record<string, unknown>) => string;
  onChange: (trackId: string) => void;
}) {
  // Un grupo por canción, como el selector de destino de salto: con cinco
  // canciones hay cinco «Drums» y la lista plana no deja saber cuál es cuál.
  // Una pista que suena en varias canciones sale en cada grupo; es la misma
  // pista (mismo id), así que elegirla en cualquiera de ellos da lo mismo.
  const hasTracks = trackGroups.length > 0;
  return (
    <label className="lt-settings-field">
      <span className="lt-settings-field-label">
        {t("transport.automation.trackLabel")}
      </span>
      <select value={value} onChange={(event) => onChange(event.target.value)}>
        <option value="" disabled>
          {t(
            hasTracks
              ? "transport.automation.chooseTrack"
              : "transport.automation.noTracks",
          )}
        </option>
        {trackGroups.map((group) => (
          <optgroup
            key={group.region?.id ?? "__no_song__"}
            label={
              group.region
                ? group.region.name
                : t("transport.automation.tracksNoSong")
            }
          >
            {group.tracks.map((track) => (
              <option key={track.id} value={track.id}>
                {track.name}
              </option>
            ))}
          </optgroup>
        ))}
      </select>
    </label>
  );
}
