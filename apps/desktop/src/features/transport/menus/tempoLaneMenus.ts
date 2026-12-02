import { promptDialog } from "../../../shared/dialog/dialogService";
import type { TransportSnapshot } from "@libretracks/shared/models";
import {
  applySongChangesAt,
  deleteSongPitchChange,
  updateSongPitchChange,
  deleteSongTempoMarker,
  insertSongSpeedPoint,
  moveSongSpeedPoint,
  setSongSpeedBpm,
  setSongClickTempoAt,
  setSongTempoMarkerSpeed,
} from "../desktopApi";
import { parseBpmDraft } from "../tempo/tempoFieldInput";
import { formatTempoBpm, type TempoEnvelopePoint } from "../tempo/tempoEnvelope";
import { formatSemitoneLabel, type PitchEnvelopePoint } from "../tempo/pitchEnvelope";
import { transposeKey, type SectionMarkerSummary } from "@libretracks/shared/models";
import { tempoRampAction } from "../tempo/tempoRampAction";
import type { ContextMenuAction } from "../types";
import { useTimelineUIStore } from "../uiStore";
import type { TimelineMenuDeps } from "./timelineMenus";

/**
 * El carril de automatización de tempo (tempo/TempoLaneOverlay): cambiar el
 * tempo de un punto, moverlo, añadirlo y sus menús. Aparte de timelineMenus.ts
 * (que tiene un presupuesto de tamaño), como automationMenus.
 */
export function createTempoLaneMenus(
  getDeps: () => TimelineMenuDeps,
  createTimeSignatureMarkerAt: (positionSeconds: number) => Promise<void> | void,
) {
  // ── Carril de automatización de tempo (tempo/TempoLaneOverlay) ─────────
  // Cada edición es un paso de deshacer y se publica como cualquier cambio de
  // tempo: refresca la vista (el timeline se estira) y aplica el snapshot.
  async function applyTempoLaneEdit(
    call: () => Promise<TransportSnapshot>,
    bpm: number | null,
  ) {
    const d = getDeps();
    await d.runAction(async () => {
      const nextSnapshot = await call();
      d.optimisticallyAppliedRevisionsRef.current.add(nextSnapshot.projectRevision);
      await d.refreshSongView({ sync: true });
      d.applyPlaybackSnapshot(nextSnapshot);
      if (bpm != null) {
        d.setStatus(d.t("transport.tempoLane.statusChanged", { bpm: formatTempoBpm(bpm) }));
      }
    });
  }

  /** Pone el tempo que suena desde un punto: el audio cambia de velocidad.
   * Una marca que solo describía la grabación pasa a ser punto de velocidad. */
  async function tempoLaneSetBpm(point: TempoEnvelopePoint, bpm: number) {
    await applyTempoLaneEdit(() => {
      if (point.kind === "regionStart") {
        return setSongSpeedBpm({ regionId: point.regionId }, bpm);
      }
      if (point.kind === "speed" && point.marker) {
        return setSongSpeedBpm({ markerId: point.marker.id }, bpm);
      }
      return insertSongSpeedPoint(point.seconds, bpm);
    }, bpm);
  }

  async function tempoLaneMovePoint(
    point: TempoEnvelopePoint,
    seconds: number,
    bpm: number | null,
  ) {
    if (!point.marker) return;
    const markerId = point.marker.id;
    await applyTempoLaneEdit(() => moveSongSpeedPoint(markerId, seconds, bpm), bpm);
  }

  async function tempoLaneInsertPoint(seconds: number, bpm?: number) {
    await applyTempoLaneEdit(() => insertSongSpeedPoint(seconds, bpm), bpm ?? null);
  }

  /** Menú de la regla: las dos formas de tempo, separadas. «Ajustar el clic»
   * solo mueve la cuadrícula, el clic y la voz guía; «Cambiar la velocidad»
   * acelera o frena el audio (un punto del carril de tempo). */
  function rulerTempoItems(seconds: number, currentBpm: number): ContextMenuAction[] {
    const d = getDeps();
    const ask = async (label: string) =>
      parseBpmDraft((await promptDialog(label, formatTempoBpm(currentBpm))) ?? "");
    return [
      {
        label: d.t("transport.tempoLane.clickTempoHere"),
        disabled: !d.song,
        onSelect: async () => {
          const bpm = await ask(d.t("transport.tempoLane.clickTempoPrompt"));
          if (bpm === null) return;
          await applyTempoLaneEdit(() => setSongClickTempoAt(seconds, bpm), null);
          d.setStatus(d.t("transport.tempoLane.clickTempoStatus", { bpm: formatTempoBpm(bpm) }));
        },
      },
      {
        label: d.t("transport.tempoLane.speedFromHere"),
        disabled: !d.song,
        onSelect: async () => {
          const bpm = await ask(d.t("transport.tempoLane.bpmPrompt"));
          if (bpm === null) return;
          await applyTempoLaneEdit(() => insertSongSpeedPoint(seconds, bpm), bpm);
        },
      },
    ];
  }

  function tempoLanePointMenu(point: TempoEnvelopePoint): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const marker = point.marker;
    const actions: ContextMenuAction[] = [];
    if (marker?.sourceBpm) {
      actions.push({
        label: t("transport.tempoLane.speedPercent", {
          percent: Math.round((marker.bpm / marker.sourceBpm) * 100),
        }),
        disabled: true,
        onSelect: () => undefined,
      });
    } else if (point.kind === "describe") {
      actions.push({
        label: t("transport.tempoLane.describesRecording"),
        disabled: true,
        onSelect: () => undefined,
      });
    }
    actions.push({
      label: t("transport.tempoLane.setBpm"),
      onSelect: async () => {
        const nextBpm = parseBpmDraft(
          (await promptDialog(t("transport.tempoLane.bpmPrompt"), formatTempoBpm(point.bpm))) ?? "",
        );
        if (nextBpm === null) return;
        await tempoLaneSetBpm(point, nextBpm);
      },
    });
    if (marker) {
      actions.push(tempoRampAction(marker, { ...d, song: d.songRef.current }));
      actions.push({
        label: t(marker.sourceBpm ? "transport.tempoLane.clearSpeed" : "transport.tempoLane.makeSpeed"),
        onSelect: () =>
          applyTempoLaneEdit(() => setSongTempoMarkerSpeed(marker.id, !marker.sourceBpm), null),
      });
      actions.push({
        label: t("transport.tempoLane.deletePoint"),
        onSelect: () => applyTempoLaneEdit(() => deleteSongTempoMarker(marker.id), null),
      });
    }
    return actions;
  }

  function tempoLaneEmptyMenu(seconds: number): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const insideSong = (d.songRef.current?.regions ?? []).some(
      (region) => seconds >= region.startSeconds && seconds < region.endSeconds,
    );
    return [
      {
        label: insideSong ? t("transport.tempoLane.addPoint") : t("transport.tempoLane.outsideSong"),
        disabled: !insideSong,
        onSelect: () => tempoLaneInsertPoint(seconds),
      },
      {
        label: t("transport.tempoLane.createMeter"),
        disabled: !d.songRef.current,
        onSelect: () => createTimeSignatureMarkerAt(seconds),
      },
      {
        label: t("transport.tempoLane.hide"),
        onSelect: () => useTimelineUIStore.getState().setTempoLaneVisible(false),
      },
    ];
  }

  /** «Desde aquí» (barra superior): tempo y/o tono que suenan desde el
   * cabezal. Un solo paso de deshacer. */
  async function applyChangesAtCursor(changes: { bpm?: number | null; semitones?: number | null }) {
    const d = getDeps();
    const at = d.displayPositionSecondsRef.current;
    await applyTempoLaneEdit(() => applySongChangesAt(at, changes), changes.bpm ?? null);
    if (changes.semitones != null) {
      d.setStatus(d.t("transport.changesFromHere.pitchApplied", { semitones: formatSemitones(changes.semitones) }));
    }
  }

  async function deletePitchChange(changeId: string) {
    await applyTempoLaneEdit(() => deleteSongPitchChange(changeId), null);
  }

  // ── Carril de tono (tempo/PitchLaneOverlay) ──────────────────────────
  // Cada cambio es audible (transpone sin cambiar la velocidad), rige hasta
  // el siguiente punto, se oye en todas las vistas y se deshace en un paso.
  function pitchStatus(semitones: number) {
    const d = getDeps();
    d.setStatus(d.t("transport.changesFromHere.pitchApplied", { semitones: formatSemitoneLabel(semitones) }));
  }

  async function pitchLaneSetSemitones(point: PitchEnvelopePoint, semitones: number) {
    await applyTempoLaneEdit(
      () =>
        point.changeId
          ? updateSongPitchChange(point.changeId, { semitones })
          : applySongChangesAt(point.regionStartSeconds, { semitones }),
      null,
    );
    pitchStatus(semitones);
  }

  async function pitchLaneMovePoint(point: PitchEnvelopePoint, seconds: number, semitones: number | null) {
    if (!point.changeId) return;
    const changeId = point.changeId;
    await applyTempoLaneEdit(() => updateSongPitchChange(changeId, { semitones, startSeconds: seconds }), null);
  }

  async function pitchLaneInsertPoint(seconds: number, semitones: number) {
    await applyTempoLaneEdit(() => applySongChangesAt(seconds, { semitones }), null);
    pitchStatus(semitones);
  }

  /** «−2 … +2» y «Otro…»: los saltos de tono habituales en un clic. */
  function semitoneChoices(
    current: number,
    regionKey: string | null,
    apply: (semitones: number) => void,
  ): ContextMenuAction[] {
    const d = getDeps();
    const choices = [-2, -1, 1, 2].map((step) => current + step).filter((value) => value >= -12 && value <= 12);
    return [
      ...choices.map((value) => ({
        label: `${formatSemitoneLabel(value)}${regionKey ? ` (${transposeKey(regionKey, value)})` : ""}`,
        onSelect: () => apply(value),
      })),
      {
        label: d.t("transport.pitchLane.other"),
        onSelect: async () => {
          const raw = (await promptDialog(d.t("transport.pitchLane.prompt"), formatSemitoneLabel(current))) ?? "";
          const value = Number.parseInt(raw.replace("+", ""), 10);
          if (Number.isFinite(value) && value >= -12 && value <= 12) apply(value);
        },
      },
    ];
  }

  function pitchLanePointMenu(point: PitchEnvelopePoint): ContextMenuAction[] {
    const d = getDeps();
    const actions = semitoneChoices(point.semitones, point.regionKey, (value) =>
      void pitchLaneSetSemitones(point, value),
    );
    if (point.changeId) {
      const changeId = point.changeId;
      actions.push({
        label: d.t("transport.pitchLane.deletePoint"),
        onSelect: () => applyTempoLaneEdit(() => deleteSongPitchChange(changeId), null),
      });
    }
    return actions;
  }

  function pitchLaneEmptyMenu(seconds: number): ContextMenuAction[] {
    const d = getDeps();
    const region = (d.songRef.current?.regions ?? []).find(
      (candidate) => seconds >= candidate.startSeconds && seconds < candidate.endSeconds,
    );
    if (!region) {
      return [{ label: d.t("transport.tempoLane.outsideSong"), disabled: true, onSelect: () => undefined }];
    }
    const current = regionTransposeAtView(region, seconds);
    return [
      ...semitoneChoices(current, region.key ?? null, (value) => void pitchLaneInsertPoint(seconds, value)).map(
        (action) => ({ ...action, section: d.t("transport.pitchLane.addFromHere") }),
      ),
      {
        label: d.t("transport.pitchLane.hide"),
        onSelect: () => useTimelineUIStore.getState().setPitchLaneVisible(false),
      },
    ];
  }

  /** Menú de una sección: subir o bajar el tono desde ella (el coro, p. ej.). */
  function sectionPitchActions(section: SectionMarkerSummary): ContextMenuAction[] {
    const d = getDeps();
    const region = (d.songRef.current?.regions ?? []).find(
      (candidate) => section.startSeconds >= candidate.startSeconds && section.startSeconds < candidate.endSeconds,
    );
    if (!region) return [];
    const current = regionTransposeAtView(region, section.startSeconds);
    return semitoneChoices(current, region.key ?? null, (value) =>
      void pitchLaneInsertPoint(section.startSeconds, value),
    ).map((action) => ({ ...action, section: d.t("transport.pitchLane.fromSection") }));
  }

  return {
    pitchLaneSetSemitones,
    pitchLaneMovePoint,
    pitchLaneInsertPoint,
    pitchLanePointMenu,
    pitchLaneEmptyMenu,
    sectionPitchActions,
    applyChangesAtCursor,
    deletePitchChange,
    tempoLaneSetBpm,
    tempoLaneMovePoint,
    tempoLaneInsertPoint,
    rulerTempoItems,
    tempoLanePointMenu,
    tempoLaneEmptyMenu,
  };
}

/** La transposición que suena en un instante (segundos de vista). */
function regionTransposeAtView(
  region: { transposeSemitones: number; pitchChanges?: { startSeconds: number; semitones: number }[] },
  seconds: number,
): number {
  let semitones = region.transposeSemitones;
  for (const change of [...(region.pitchChanges ?? [])].sort((a, b) => a.startSeconds - b.startSeconds)) {
    if (change.startSeconds > seconds + 1e-6) break;
    semitones = change.semitones;
  }
  return semitones;
}

/** «+2», «-3», «0». */
export function formatSemitones(semitones: number): string {
  return semitones > 0 ? `+${semitones}` : String(semitones);
}
