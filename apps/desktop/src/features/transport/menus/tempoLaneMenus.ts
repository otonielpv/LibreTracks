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
  setSongSpeedRamp,
  setSongTempoMarkerSpeed,
} from "../desktopApi";
import { parseBpmDraft } from "../tempo/tempoFieldInput";
import { formatTempoBpm, tempoEnvelopePoints, type TempoEnvelopePoint } from "../tempo/tempoEnvelope";
import { lanePointBeforeSeconds, tempoLaneRampItem } from "../tempo/tempoLaneRamp";
import { formatSemitoneLabel, type PitchEnvelopePoint } from "../tempo/pitchEnvelope";
import { getEffectiveBpmAt, regionTransposeAt, transposeKey, type SectionMarkerSummary } from "@libretracks/shared/models";
import type { ContextMenuAction } from "../types";
import { useTimelineUIStore } from "../uiStore";
import { formatClock, formatMusicalPosition } from "../helpers";
import { openAddKeyChangePicker } from "../keyChanges/keyChangeMenus";
import { musicalPositionToSeconds, parseMusicalPosition } from "../mobile/musicalPosition";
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
    doneStatus?: string,
  ) {
    const d = getDeps();
    // Un fallo lo pinta runAction en la barra de estado: el aviso de éxito va
    // DENTRO para no taparlo.
    await d.runAction(async () => {
      const nextSnapshot = await call();
      d.optimisticallyAppliedRevisionsRef.current.add(nextSnapshot.projectRevision);
      await d.refreshSongView({ sync: true });
      d.applyPlaybackSnapshot(nextSnapshot);
      if (bpm != null) {
        d.setStatus(d.t("transport.tempoLane.statusChanged", { bpm: formatTempoBpm(bpm) }));
      }
      if (doneStatus) d.setStatus(doneStatus);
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

  /** Rampa desde un punto hasta el siguiente de su canción: el audio desliza. */
  async function tempoLaneSetRamp(point: TempoEnvelopePoint, ramp: boolean) {
    const ref = point.marker ? { markerId: point.marker.id } : { regionId: point.regionId };
    const { t } = getDeps();
    await applyTempoLaneEdit(
      () => setSongSpeedRamp(ref, ramp),
      null,
      t(ramp ? "transport.status.tempoRampOn" : "transport.status.tempoRampOff", {
        time: formatClock(point.seconds),
      }),
    );
  }

  function lanePoints(): TempoEnvelopePoint[] {
    const song = getDeps().songRef.current;
    return song ? tempoEnvelopePoints(song) : [];
  }

  /** Menú de la regla: el tempo del clic y la rejilla. Solo mueve la
   * cuadrícula, el clic y la voz guía; la velocidad del audio se cambia en
   * el carril de tempo (cada punto deja también su marca de BPM en la regla,
   * para que el clic siga al audio). */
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
    actions.push(tempoLaneRampItem(lanePoints(), point, t, tempoLaneSetRamp));
    if (marker) {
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

  /** Un punto de velocidad con el tempo escrito (por defecto, el que suena). */
  async function insertTypedTempoAt(seconds: number) {
    const d = getDeps();
    const song = d.songRef.current;
    if (!song) return;
    const current = getEffectiveBpmAt(song, seconds);
    const bpm = parseBpmDraft((await promptDialog(d.t("transport.tempoLane.bpmPrompt"), formatTempoBpm(current))) ?? "");
    if (bpm === null) return;
    await tempoLaneInsertPoint(seconds, bpm);
  }

  /**
   * Edit → Canción: dónde poner un cambio sin mover el cursor (en esa vista
   * no se ve la línea de tiempo): el principio de cada sección de la canción
   * o un compás escrito. El arranque de la canción no sale: ya tiene su
   * control (el tempo y la transposición de la canción).
   */
  function songChangePlaces(regionId: string, onPick: (seconds: number) => void): ContextMenuAction[] {
    const d = getDeps();
    const song = d.songRef.current;
    const region = song?.regions.find((candidate) => candidate.id === regionId);
    if (!song || !region) return [];
    const inside = (seconds: number) => seconds > region.startSeconds + 0.001 && seconds < region.endSeconds;
    const sections = [...(song.sectionMarkers ?? [])]
      .filter((section) => inside(section.startSeconds))
      .sort((a, b) => a.startSeconds - b.startSeconds);
    return [
      ...sections.map((section) => ({
        label: `${section.name} · ${formatMusicalPosition(section.startSeconds, song)}`,
        section: d.t("setlistView.changes.atSection"),
        onSelect: () => onPick(section.startSeconds),
      })),
      {
        label: d.t("setlistView.changes.atBar"),
        section: sections.length > 0 ? "" : undefined,
        onSelect: async () => {
          const current = getDeps().songRef.current;
          const raw = await promptDialog(
            d.t("setlistView.changes.barPrompt"),
            formatMusicalPosition(region.startSeconds, current).split(".")[0],
          );
          const parsed = raw ? parseMusicalPosition(raw) : null;
          if (!parsed || !current) return;
          const seconds = musicalPositionToSeconds(parsed, current, current.durationSeconds);
          if (inside(seconds)) onPick(seconds);
          else d.setStatus(d.t("setlistView.changes.barOutside"));
        },
      },
    ];
  }

  /** «Añadir cambio de tempo»: el sitio, y luego el tempo escrito. */
  function addTempoChangeItems(regionId: string): ContextMenuAction[] {
    return songChangePlaces(regionId, (seconds) => void insertTypedTempoAt(seconds));
  }

  /** «Añadir cambio de nota» (sección Nota): el sitio, y luego la nota. */
  function addKeyChangeItems(regionId: string): ContextMenuAction[] {
    return songChangePlaces(regionId, (seconds) => {
      const d = getDeps();
      const region = d.songRef.current?.regions.find((candidate) => candidate.id === regionId);
      if (region) openAddKeyChangePicker(region, seconds, d);
    });
  }

  /** «Añadir cambio de tono»: el sitio, y luego los semitonos (−2 … +2, Otro…). */
  function addPitchChangeItems(regionId: string): ContextMenuAction[] {
    return songChangePlaces(regionId, (seconds) => {
      const d = getDeps();
      const region = d.songRef.current?.regions.find((candidate) => candidate.id === regionId);
      if (!region) return;
      const position = d.contextMenuPositionRef.current;
      const next = { x: position.x + 12, y: position.y + 12 };
      d.contextMenuPositionRef.current = next;
      d.setContextMenu({
        ...next,
        title: `${d.t("setlistView.changes.addPitch")} · ${formatMusicalPosition(seconds, d.songRef.current)}`,
        actions: semitoneChoices(
          regionTransposeAt(region, seconds),
          region.key ?? null,
          (value) => void pitchLaneInsertPoint(seconds, value),
        ),
      });
    });
  }

  function tempoLaneEmptyMenu(seconds: number): ContextMenuAction[] {
    const d = getDeps();
    const { t } = d;
    const insideSong = (d.songRef.current?.regions ?? []).some(
      (region) => seconds >= region.startSeconds && seconds < region.endSeconds,
    );
    // Clic derecho sobre el tramo entre dos puntos: su rampa, lo primero.
    const points = lanePoints();
    const rampFrom = lanePointBeforeSeconds(points, seconds);
    return [
      ...(rampFrom ? [tempoLaneRampItem(points, rampFrom, t, tempoLaneSetRamp)] : []),
      {
        label: insideSong ? t("transport.tempoLane.addPoint") : t("transport.tempoLane.outsideSong"),
        disabled: !insideSong,
        onSelect: () => tempoLaneInsertPoint(seconds),
      },
      {
        label: t("transport.tempoLane.addPointTyped"),
        disabled: !insideSong,
        onSelect: () => insertTypedTempoAt(seconds),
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

  /** Los semitonos de un cambio de tono por su id (barra de transposición). */
  async function setPitchChangeSemitones(changeId: string, semitones: number) {
    await applyTempoLaneEdit(() => updateSongPitchChange(changeId, { semitones }), null);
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
    const current = regionTransposeAt(region, seconds);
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
    const current = regionTransposeAt(region, section.startSeconds);
    return semitoneChoices(current, region.key ?? null, (value) =>
      void pitchLaneInsertPoint(section.startSeconds, value),
    ).map((action) => ({ ...action, section: d.t("transport.pitchLane.fromSection") }));
  }

  /** «Añadir pista de tempo / de tono» en los menús de la columna de pistas
   * (clic derecho en una pista y botón de pista nueva). Solo las que faltan y
   * solo con canciones: fuera de ellas el audio no se estira. */
  function addLaneTrackItems(): ContextMenuAction[] {
    const d = getDeps();
    if ((d.songRef.current?.regions ?? []).length === 0) return [];
    const ui = useTimelineUIStore.getState();
    const items: ContextMenuAction[] = [];
    if (!ui.tempoLaneVisible) {
      items.push({
        label: d.t("transport.tempoLane.addTrack"),
        onSelect: () => useTimelineUIStore.getState().setTempoLaneVisible(true),
      });
    }
    if (!ui.pitchLaneVisible) {
      items.push({
        label: d.t("transport.pitchLane.addTrack"),
        onSelect: () => useTimelineUIStore.getState().setPitchLaneVisible(true),
      });
    }
    return items;
  }

  return {
    addLaneTrackItems,
    addTempoChangeItems,
    addPitchChangeItems,
    addKeyChangeItems,
    pitchLaneSetSemitones,
    setPitchChangeSemitones,
    pitchLaneMovePoint,
    pitchLaneInsertPoint,
    pitchLanePointMenu,
    pitchLaneEmptyMenu,
    sectionPitchActions,
    tempoLaneSetBpm,
    tempoLaneMovePoint,
    tempoLaneInsertPoint,
    tempoLaneSetRamp,
    rulerTempoItems,
    tempoLanePointMenu,
    tempoLaneEmptyMenu,
  };
}
