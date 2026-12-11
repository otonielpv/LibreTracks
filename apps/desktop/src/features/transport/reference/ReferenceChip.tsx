import { useTranslation } from "react-i18next";

import { useIsReferenceRegion } from "./useReferenceMode";
import "./reference.css";

/** Marca visible de que una canción es una versión de referencia (solo lectura). */
export function ReferenceChip({ regionId, className }: { regionId: string; className?: string }) {
  const { t } = useTranslation();
  if (!useIsReferenceRegion(regionId)) return null;
  return (
    <span
      className={["lt-reference-chip", className].filter(Boolean).join(" ")}
      title={t("reference.chipTitle")}
      aria-label={t("reference.chipTitle")}
    >
      {t("reference.chip")}
    </span>
  );
}
