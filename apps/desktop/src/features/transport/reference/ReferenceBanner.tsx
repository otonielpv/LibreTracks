import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { isMobileApp } from "../desktopApi";
import { classifySetlistLayout } from "../setlist/useSetlistLayout";
import { ReferenceCuesExport, useReferenceSongs } from "./ReferenceCuesExport";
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
  const regions = useReferenceSongs();
  const [status, setStatus] = useState<string | null>(null);
  // Se puede cerrar el aviso; vuelve a salir si cambia la sesión o las canciones
  // de referencia. Exportar cues sigue disponible en el panel de Cues.
  const identity = `${reference?.sourceTitle ?? ""}|${referenceRegions.map((entry) => entry.regionId).join(",")}`;
  const [closedFor, setClosedFor] = useState<string | null>(null);
  if (regions.length === 0 || closedFor === identity) return null;

  return (
    <div className="lt-reference-banner" role="status" data-size={size} data-touch={isMobileApp}>
      <div className="lt-reference-banner-text">
        {reference ? (
          <>
            <strong>{t("reference.banner")}</strong>{" "}
            <span>{t("reference.bannerBody", { name: reference.sourceTitle })}</span>
          </>
        ) : (
          <>
            <strong>{t("reference.bannerSongs", { count: regions.length })}</strong>{" "}
            <span>{t("reference.bannerSongsBody", { names: regions.map((region) => region.name).join(", ") })}</span>
          </>
        )}
        {status ? <div>{status}</div> : null}
      </div>
      <ReferenceCuesExport onStatus={setStatus} />
      <button
        type="button"
        className="lt-reference-banner-toggle"
        aria-label={t("reference.hideBanner")}
        title={t("reference.hideBanner")}
        onClick={() => setClosedFor(identity)}
      >
        <span className="material-symbols-outlined" aria-hidden="true">close</span>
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
