import { create } from "zustand";
import {
  gridSettingKey,
  readStoredGridSetting,
  setGridSetting,
  storeGridSetting,
  type GridSetting,
} from "@libretracks/shared/gridMode";

/**
 * El menú «Rejilla» (como el de Ableton). La rejilla elegida la leen el dibujo
 * y `snapToTimelineGrid`, así que manda en todas las vistas. Si se ajusta o no
 * lo decide el imán (`snapEnabled`), no este menú.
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
  },
  toggleTriplet: () => {
    const current = get().setting;
    get().choose({ ...current, triplet: !current.triplet });
  },
}));
