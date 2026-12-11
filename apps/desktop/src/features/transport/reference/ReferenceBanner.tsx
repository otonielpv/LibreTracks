import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { captureCuePack, exportCuePack, isMobileApp } from "../desktopApi";
import { useSongStore } from "../songStore";
import { classifySetlistLayout } from "../setlist/useSetlistLayout";
import { useReferenceMode, useReferenceRegions } from "./useReferenceMode";
import "./reference.css";

/** Una de las tres clases de tamaño de la app: wide, medium, short. */
export type ReferenceBannerSize = "wide" | "medium" | "short";

/**
 * Franja fija de una sesión de referencia: dice que es de solo lectura y deja
 * devolver el trabajo (D7): exporta los cues y clips MIDI de una canción como
 * `.ltcues`, con el flujo de siempre (`capture_cue_pack` + `export_cue_pack`).
 */
export function ReferenceBanner({ size: forced }: { size?: ReferenceBannerSize }) {
  const { t } = useTranslation();
  const measured = useWindowSizeClass();
  const size = forced ?? measured;
  const reference = useReferenceMode();
  const referenceRegions = useReferenceRegions();
  const allRegions = useSongStore((state) => state.song?.regions);
  const [regionId, setRegionId] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  // Se puede plegar el aviso; vuelve a salir entero si cambia la sesión o las
  // canciones de referencia. La franja plegada conserva «Exportar cues…».
  const identity = `${reference?.sourceTitle ?? ""}|${(referenceRegions ?? []).map((entry) => entry.regionId).join(",")}`;
  const [collapsedFor, setCollapsedFor] = useState<string | null>(null);
  const collapsed = collapsedFor === identity;
  // Sesión de referencia entera: todas las canciones. En una sesión normal,
  // solo las canciones de referencia que se importaron.
  const regions = reference
    ? allRegions
    : allRegions?.filter((region) => referenceRegions.some((entry) => entry.regionId === region.id));
  if (!reference && (!regions || regions.length === 0)) return null;

  const chosen = regionId || regions?.[0]?.id || "";
  const exportCues = async () => {
    const song = useSongStore.getState().song;
    const region = song?.regions.find((item) => item.id === chosen);
    if (!song || !region) return;
    const inRegion = (at: number) => at >= region.startSeconds && at < region.endSeconds;
    const clipIds = (song.midiClips ?? []).filter((clip) => inRegion(clip.timelineStartSeconds)).map((clip) => clip.id);
    const cueIds = (song.automationCues ?? []).filter((cue) => inRegion(cue.atSeconds)).map((cue) => cue.id);
    if (clipIds.length === 0 && cueIds.length === 0) {
      setStatus(t("reference.noCues"));
      return;
    }
    const pack = { ...(await captureCuePack({ regionId: region.id, clipIds, cueIds })), name: region.name };
    setStatus(
      (await exportCuePack(pack)) ? t("reference.exportedCues", { name: region.name }) : null,
    );
  };

  return (
    <div className="lt-reference-banner" role="status" data-size={size} data-touch={isMobileApp} data-collapsed={collapsed}>
      <div className="lt-reference-banner-text">
        {reference ? (
          <>
            <strong>{t("reference.banner")}</strong>
            {collapsed ? null : <>{" "}<span>{t("reference.bannerBody", { name: reference.sourceTitle })}</span></>}
          </>
        ) : (
          <>
            <strong>{t("reference.bannerSongs", { count: regions?.length ?? 0 })}</strong>
            {collapsed ? null : <>{" "}<span>{t("reference.bannerSongsBody", { names: (regions ?? []).map((region) => region.name).join(", ") })}</span></>}
          </>
        )}
        {status ? <div>{status}</div> : null}
      </div>
      {regions && regions.length > 1 ? (
        <select
          aria-label={t("reference.exportCuesFor")}
          value={chosen}
          onChange={(event) => setRegionId(event.target.value)}
        >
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
      <button
        type="button"
        className="lt-reference-banner-toggle"
        aria-expanded={!collapsed}
        aria-label={collapsed ? t("reference.showBanner") : t("reference.hideBanner")}
        title={collapsed ? t("reference.showBanner") : t("reference.hideBanner")}
        onClick={() => setCollapsedFor(collapsed ? null : identity)}
      >
        <span className="material-symbols-outlined" aria-hidden="true">{collapsed ? "expand_more" : "close"}</span>
      </button>
    </div>
  );
}

/** La clase de tamaño de la ventana; solo re-renderiza cuando cambia la clase. */
function useWindowSizeClass(): ReferenceBannerSize {
  const [size, setSize] = useState<ReferenceBannerSize>(() =>
    classifySetlistLayout(window.innerWidth, window.innerHeight),
  );
  useEffect(() => {
    const update = () => setSize(classifySetlistLayout(window.innerWidth, window.innerHeight));
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);
  return size;
}
