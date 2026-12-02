import { create } from "zustand";
import {
  DEFAULT_GRID_SETTING,
  gridSettingKey,
  readStoredGridSetting,
  setGridSetting,
  storeGridSetting,
  type GridSetting,
} from "@libretracks/shared/gridMode";

import { useTimelineUIStore } from "../uiStore";

/**
 * El menú «Rejilla» (como el de Ableton). La rejilla elegida la leen el dibujo
 * y `snapToTimelineGrid`, así que manda en todas las vistas. «Off» es mover
 * libre: apaga el ajuste (`snapEnabled`); cualquier otra opción lo enciende.
 */
type GridSettingState = {
  setting: GridSetting;
  /** Cambia con cada ajuste: dependencia para recalcular la rejilla. */
  key: string;
  choose: (setting: GridSetting) => void;
  toggleTriplet: () => void;
};

const initial = readStoredGridSetting();
setGridSetting(initial);

export const useGridSettingStore = create<GridSettingState>((set, get) => ({
  setting: initial,
  key: gridSettingKey(initial),
  choose: (setting) => {
    setGridSetting(setting);
    storeGridSetting(setting);
    set({ setting, key: gridSettingKey(setting) });
    useTimelineUIStore.getState().setSnapEnabled(setting.mode !== "off");
  },
  toggleTriplet: () => {
    const current = get().setting;
    get().choose({ ...current, triplet: !current.triplet });
  },
}));

// Un «Off» guardado deja el ajuste apagado al abrir; encender el imán con la
// rejilla en «Off» vuelve a la de siempre.
if (initial.mode === "off") {
  queueMicrotask(() => useTimelineUIStore.getState().setSnapEnabled(false));
}
useTimelineUIStore.subscribe((state, previous) => {
  if (state.snapEnabled && !previous.snapEnabled && useGridSettingStore.getState().setting.mode === "off") {
    const triplet = useGridSettingStore.getState().setting.triplet;
    useGridSettingStore.getState().choose({ ...DEFAULT_GRID_SETTING, triplet });
  }
});
