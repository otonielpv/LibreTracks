import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  ADAPTIVE_GRID_WIDTHS,
  FIXED_GRID_VALUES,
  type GridSetting,
} from "@libretracks/shared/gridMode";

import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { useGridSettingStore } from "./gridSettingStore";

/** Texto corto del ajuste: «1/16», «Estrecha»… (+ «T» en tresillos). */
export function gridSettingLabel(setting: GridSetting, t: (key: string) => string): string {
  const base =
    setting.mode === "fixed"
      ? t(`timelineToolbar.grid.fixed.${setting.value}`)
      : t(`timelineToolbar.grid.adaptive.${setting.width}`);
  return setting.triplet ? `${base} · T` : base;
}

/**
 * El menú «Rejilla»: adaptable (según el zoom) o fija (una figura), y
 * tresillos. Decide a dónde se ajustan los clips al moverlos, recortarlos o
 * cortarlos, y qué líneas dibuja la rejilla. Encender o apagar el ajuste es
 * cosa del imán de al lado (y de Mayúsculas mientras se arrastra).
 *
 * Un botón de icono, como el imán, para no alargar la barra; el panel usa el
 * mismo popover que Vamp o Salto (en el móvil, la hoja de abajo).
 */
export function GridMenuButton() {
  const { t } = useTranslation();
  const setting = useGridSettingStore((state) => state.setting);
  const choose = useGridSettingStore((state) => state.choose);
  const toggleTriplet = useGridSettingStore((state) => state.toggleTriplet);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!rootRef.current?.contains(target) && !panelRef.current?.contains(target)) setOpen(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", escape);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", escape);
    };
  }, [open]);

  const label = gridSettingLabel(setting, t);
  const isAdaptive = (width: string) => setting.mode === "adaptive" && setting.width === width;
  const isFixed = (value: string) => setting.mode === "fixed" && setting.value === value;

  const panel = open ? (
    <>
    <div
      ref={panelRef}
      className="lt-control-popover-panel lt-grid-menu-panel"
      data-lt-control-popover-panel
      role="menu"
      aria-label={t("timelineToolbar.grid.heading")}
    >
      <div className="lt-control-popover-header">
        <span>{t("timelineToolbar.grid.heading")}</span>
        <strong>{label}</strong>
      </div>
      <div className="lt-grid-menu-section">
        <span className="lt-grid-menu-heading">{t("timelineToolbar.grid.adaptiveHeading")}</span>
        <div className="lt-segmented-control" role="group">
          {ADAPTIVE_GRID_WIDTHS.map((width) => (
            <button
              key={width}
              type="button"
              role="menuitemradio"
              aria-checked={isAdaptive(width)}
              className={isAdaptive(width) ? "is-active" : ""}
              onClick={() => choose({ mode: "adaptive", width, triplet: setting.triplet })}
            >
              {t(`timelineToolbar.grid.adaptive.${width}`)}
            </button>
          ))}
        </div>
      </div>
      <div className="lt-grid-menu-section">
        <span className="lt-grid-menu-heading">{t("timelineToolbar.grid.fixedHeading")}</span>
        <div className="lt-segmented-control" role="group">
          {FIXED_GRID_VALUES.map((value) => (
            <button
              key={value}
              type="button"
              role="menuitemradio"
              aria-checked={isFixed(value)}
              className={isFixed(value) ? "is-active" : ""}
              onClick={() => choose({ mode: "fixed", value, triplet: setting.triplet })}
            >
              {t(`timelineToolbar.grid.fixed.${value}`)}
            </button>
          ))}
        </div>
      </div>
      <div className="lt-grid-menu-section">
        <div className="lt-segmented-control" role="group">
          <button
            type="button"
            role="menuitemcheckbox"
            aria-checked={setting.triplet}
            className={setting.triplet ? "is-active" : ""}
            onClick={() => toggleTriplet()}
          >
            {t("timelineToolbar.grid.triplet")}
          </button>
        </div>
      </div>
    </div>
    <ScrollHint />
    </>
  ) : null;
  const renderPanelInDocument = open && document.documentElement.classList.contains("lt-mobile");

  return (
    <div className={`lt-control-popover lt-grid-menu ${open ? "is-open" : ""}`} ref={rootRef}>
      <button
        type="button"
        className={`lt-icon-button ${open ? "is-active" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={t("timelineToolbar.grid.title", { value: label })}
        title={t("timelineToolbar.grid.title", { value: label })}
        onClick={() => setOpen((value) => !value)}
      >
        <span className="material-symbols-outlined" aria-hidden="true">
          grid_4x4
        </span>
      </button>
      {renderPanelInDocument
        ? createPortal(<div className="lt-control-popover-portal">{panel}</div>, document.body)
        : panel}
    </div>
  );
}
