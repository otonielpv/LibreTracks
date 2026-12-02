import { useMemo } from "react";

import type { TimelineMenus } from "../menus/timelineMenus";
import type { ChangesFromHereActions } from "./ChangesFromHere";
import type { PitchLaneActions } from "./PitchLaneOverlay";
import type { TempoLaneActions } from "./TempoLaneOverlay";
import { formatSemitoneLabel } from "./pitchEnvelope";
import { formatTempoBpm } from "./tempoEnvelope";

/**
 * Las acciones de los carriles de tempo y tono y del panel «Desde aquí»: son
 * las de los menús (un paso de deshacer cada una), estables entre renders.
 * Fuera de TransportPanelContent, que tiene un presupuesto de tamaño.
 */
export function useLaneActions(timelineMenus: TimelineMenus, t: (key: string) => string) {
  const tempoLaneActions = useMemo<TempoLaneActions>(
    () => ({
      setPointBpm: timelineMenus.tempoLaneSetBpm,
      movePoint: timelineMenus.tempoLaneMovePoint,
      insertPoint: timelineMenus.tempoLaneInsertPoint,
      openPointMenu: (event, point) =>
        timelineMenus.openMenu(
          event,
          `${t("transport.tempoLane.trackName")} · ${formatTempoBpm(point.bpm)} BPM`,
          timelineMenus.tempoLanePointMenu(point),
        ),
      openLaneMenu: (event, seconds) =>
        timelineMenus.openMenu(event, t("transport.tempoLane.trackName"), timelineMenus.tempoLaneEmptyMenu(seconds)),
    }),
    [t, timelineMenus],
  );
  const pitchLaneActions = useMemo<PitchLaneActions>(
    () => ({
      setPointSemitones: timelineMenus.pitchLaneSetSemitones,
      movePoint: timelineMenus.pitchLaneMovePoint,
      insertPoint: timelineMenus.pitchLaneInsertPoint,
      openPointMenu: (event, point) =>
        timelineMenus.openMenu(
          event,
          `${t("transport.pitchLane.trackName")} · ${formatSemitoneLabel(point.semitones)}`,
          timelineMenus.pitchLanePointMenu(point),
        ),
      openLaneMenu: (event, seconds) =>
        timelineMenus.openMenu(event, t("transport.pitchLane.trackName"), timelineMenus.pitchLaneEmptyMenu(seconds)),
    }),
    [t, timelineMenus],
  );
  const changesFromHereActions = useMemo<ChangesFromHereActions>(
    () => ({
      apply: timelineMenus.applyChangesAtCursor,
      deletePitchChange: timelineMenus.deletePitchChange,
    }),
    [timelineMenus],
  );
  return { tempoLaneActions, pitchLaneActions, changesFromHereActions };
}
