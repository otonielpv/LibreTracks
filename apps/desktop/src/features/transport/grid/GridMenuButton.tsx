import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ADAPTIVE_GRID_WIDTHS,
  FIXED_GRID_VALUES,
  type GridSetting,
} from "@libretracks/shared/gridMode";

import { useGridSettingStore } from "./gridSettingStore";

/** Texto corto del botón: «1/16», «Estrecha», «Off»… (+ «T» en tresillos). */
export function gridSettingLabel(setting: GridSetting, t: (key: string) => string): string {
  const base =
    setting.mode === "off"
      ? t("timelineToolbar.grid.off")
      : setting.mode === "fixed"
        ? t(`timelineToolbar.grid.fixed.${setting.value}`)
        : t(`timelineToolbar.grid.adaptive.${setting.width}`);
  return setting.triplet ? `${base} · T` : base;
}

/**
 * El menú «Rejilla»: adaptable (según el zoom), fija (una figura) u «Off»
 * (mover libre), y tresillos. Decide a dónde se ajustan los clips al
 * moverlos, recortarlos o cortarlos, y qué líneas dibuja la rejilla.
 */
export function GridMenuButton() {
  const { t } = useTranslation();
  const setting = useGridSettingStore((state) => state.setting);
  const choose = useGridSettingStore((state) => state.choose);
  const toggleTriplet = useGridSettingStore((state) => state.toggleTriplet);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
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

  const pick = (next: GridSetting) => {
    choose(next);
    setOpen(false);
  };
  const isAdaptive = (width: string) => setting.mode === "adaptive" && setting.width === width;
  const isFixed = (value: string) => setting.mode === "fixed" && setting.value === value;

  return (
    <div className="lt-grid-menu" ref={rootRef}>
      <button
        type="button"
        className={`lt-grid-menu-trigger ${setting.mode === "off" ? "" : "is-active"}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t("timelineToolbar.grid.title")}
        onClick={() => setOpen((value) => !value)}
      >
        <span className="material-symbols-outlined" aria-hidden="true">
          grid_4x4
        </span>
        <span className="lt-grid-menu-label">{gridSettingLabel(setting, t)}</span>
      </button>
      {open ? (
        <div className="lt-grid-menu-popover" role="menu" aria-label={t("timelineToolbar.grid.title")}>
          <div className="lt-grid-menu-heading">{t("timelineToolbar.grid.adaptiveHeading")}</div>
          <div className="lt-grid-menu-options is-adaptive">
            {ADAPTIVE_GRID_WIDTHS.map((width) => (
              <button
                key={width}
                type="button"
                role="menuitemradio"
                aria-checked={isAdaptive(width)}
                className={isAdaptive(width) ? "is-checked" : ""}
                onClick={() => pick({ mode: "adaptive", width, triplet: setting.triplet })}
              >
                {t(`timelineToolbar.grid.adaptive.${width}`)}
              </button>
            ))}
          </div>
          <div className="lt-grid-menu-heading">{t("timelineToolbar.grid.fixedHeading")}</div>
          <div className="lt-grid-menu-options is-fixed">
            {FIXED_GRID_VALUES.map((value) => (
              <button
                key={value}
                type="button"
                role="menuitemradio"
                aria-checked={isFixed(value)}
                className={isFixed(value) ? "is-checked" : ""}
                onClick={() => pick({ mode: "fixed", value, triplet: setting.triplet })}
              >
                {t(`timelineToolbar.grid.fixed.${value}`)}
              </button>
            ))}
            <button
              type="button"
              role="menuitemradio"
              aria-checked={setting.mode === "off"}
              className={setting.mode === "off" ? "is-checked" : ""}
              onClick={() => pick({ mode: "off", triplet: setting.triplet })}
            >
              {t("timelineToolbar.grid.off")}
            </button>
          </div>
          <div className="lt-grid-menu-separator" />
          <button
            type="button"
            role="menuitemcheckbox"
            aria-checked={setting.triplet}
            className={`lt-grid-menu-triplet ${setting.triplet ? "is-checked" : ""}`}
            disabled={setting.mode === "off"}
            onClick={() => toggleTriplet()}
          >
            {t("timelineToolbar.grid.triplet")}
          </button>
          <p className="lt-grid-menu-hint">{t("timelineToolbar.grid.hint")}</p>
        </div>
      ) : null}
    </div>
  );
}
