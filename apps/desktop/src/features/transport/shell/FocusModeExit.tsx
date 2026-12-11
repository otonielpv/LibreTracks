import { useTranslation } from "react-i18next";
import { useTimelineUIStore } from "../uiStore";

/** Salida del modo enfoque fuera del Setlist (allí la da el botón junto a
 * Letra/Editar): sin las barras superiores no hay otra forma de volver. */
export function FocusModeExit() {
  const { t } = useTranslation();
  const visible = useTimelineUIStore((state) => state.focusMode && state.viewMode !== "setlist");
  const setFocusMode = useTimelineUIStore((state) => state.setFocusMode);
  if (!visible) return null;
  return (
    <button
      type="button"
      className="lt-focus-exit"
      title={t("setlistView.focus.exitTitle")}
      onClick={() => setFocusMode(false)}
    >
      <span className="material-symbols-outlined" aria-hidden="true">close_fullscreen</span>
      {t("setlistView.focus.exit")}
    </button>
  );
}
