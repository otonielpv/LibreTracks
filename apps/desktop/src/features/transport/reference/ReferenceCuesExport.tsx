import { useState } from "react";
import { useTranslation } from "react-i18next";

import { captureCuePack, exportCuePack } from "../desktopApi";
import { useSongStore } from "../songStore";
import { useReferenceMode, useReferenceRegions } from "./useReferenceMode";

/** Las canciones de referencia de la sesión: todas, o solo las importadas. */
export function useReferenceSongs() {
  const reference = useReferenceMode();
  const referenceRegions = useReferenceRegions();
  const allRegions = useSongStore((state) => state.song?.regions);
  return reference
    ? (allRegions ?? [])
    : (allRegions ?? []).filter((region) => referenceRegions.some((entry) => entry.regionId === region.id));
}

/**
 * Devolver el trabajo (D7): exporta los cues y clips MIDI de una canción de
 * referencia como `.ltcues`, con el flujo de siempre (`capture_cue_pack` +
 * `export_cue_pack`). Vive en la franja y en el panel de Cues.
 */
export function ReferenceCuesExport({ onStatus }: { onStatus?: (message: string | null) => void }) {
  const { t } = useTranslation();
  const regions = useReferenceSongs();
  const [regionId, setRegionId] = useState("");
  const [localStatus, setLocalStatus] = useState<string | null>(null);
  if (regions.length === 0) return null;
  const report = onStatus ?? setLocalStatus;

  const chosen = regionId || regions[0]?.id || "";
  const exportCues = async () => {
    const song = useSongStore.getState().song;
    const region = song?.regions.find((item) => item.id === chosen);
    if (!song || !region) return;
    const inRegion = (at: number) => at >= region.startSeconds && at < region.endSeconds;
    const clipIds = (song.midiClips ?? []).filter((clip) => inRegion(clip.timelineStartSeconds)).map((clip) => clip.id);
    const cueIds = (song.automationCues ?? []).filter((cue) => inRegion(cue.atSeconds)).map((cue) => cue.id);
    if (clipIds.length === 0 && cueIds.length === 0) {
      report(t("reference.noCues"));
      return;
    }
    const pack = { ...(await captureCuePack({ regionId: region.id, clipIds, cueIds })), name: region.name };
    report((await exportCuePack(pack)) ? t("reference.exportedCues", { name: region.name }) : null);
  };

  return (
    <>
      {regions.length > 1 ? (
        <select aria-label={t("reference.exportCuesFor")} value={chosen} onChange={(event) => setRegionId(event.target.value)}>
          {regions.map((region) => (
            <option key={region.id} value={region.id}>
              {region.name}
            </option>
          ))}
        </select>
      ) : null}
      <button type="button" onClick={() => void exportCues()}>
        {t("reference.exportCues")}
      </button>
      {onStatus ? null : localStatus ? <div role="status">{localStatus}</div> : null}
    </>
  );
}
