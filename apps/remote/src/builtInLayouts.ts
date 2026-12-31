/**
 * The layouts that ship with the remote, one per job on stage. Unlike a saved
 * layout, which is a fixed grid, these are laid out for the screen they open
 * on: the grid's rows have a fixed height, so a fixed design would end halfway
 * down a tablet and need scrolling on a phone. Recomputed when the device
 * turns, until someone edits one (from then on it is a layout like any other).
 */
import type { BuiltInLayoutId } from "@libretracks/shared/remoteLayouts";

import { getRemoteStrings } from "./i18n";
import {
  DEFAULT_METRONOME_WIDGET_HEIGHT,
  DEFAULT_TAB_HEIGHT_REM,
  LAYOUT_COLUMNS,
  LAYOUT_MAX_ROWS,
  LAYOUT_VERSION,
  defaultLayout,
  type LayoutPresetProfile,
  type LayoutTab,
  type RemoteLayout,
  type WidgetPlacement,
  type WidgetType,
} from "./remoteLayout";

/** The room a layout has: grid rows that fit without scrolling. */
export type LayoutScreen = {
  profile: LayoutPresetProfile;
  /** Too narrow for two columns (a phone held upright). */
  narrow: boolean;
  rows: number;
};

type Cell = [type: WidgetType, x: number, y: number, w: number, h: number];

/** Ids that do not change between builds, so turning the device moves the
 * widgets instead of mounting new ones (the lyrics keep their place). */
function tab(id: string, name: string, cells: Cell[]): LayoutTab {
  const seen = new Map<WidgetType, number>();
  const widgets = cells.map(([type, x, y, w, h]): WidgetPlacement => {
    const nth = (seen.get(type) ?? 0) + 1;
    seen.set(type, nth);
    return { id: `${id}-${type}-${nth}`, type, x, y, w, h };
  });
  return { id, name, widgets };
}

/** `rows` shared out by weight, always adding up to exactly `rows`. */
export function shareRows(rows: number, weights: readonly number[]): number[] {
  const total = weights.reduce((sum, weight) => sum + weight, 0);
  let used = 0;
  let weightSoFar = 0;
  return weights.map((weight) => {
    weightSoFar += weight;
    const end = Math.round((rows * weightSoFar) / total);
    const size = Math.max(1, end - used);
    used += size;
    return size;
  });
}

/** Rows of cells stacked from `x`,`y`: each row is its height and its cells'
 * types with their widths. */
function stack(x: number, y: number, rows: [height: number, cells: [WidgetType, number][]][]): Cell[] {
  const cells: Cell[] = [];
  let top = y;
  for (const [height, row] of rows) {
    let left = x;
    for (const [type, width] of row) {
      cells.push([type, left, top, width, height]);
      left += width;
    }
    top += height;
  }
  return cells;
}

const FULL = LAYOUT_COLUMNS;

/** Shorter than this, the faders have no travel left. */
const mixerRows = (rows: number) => Math.min(LAYOUT_MAX_ROWS, Math.max(20, rows));

/** The words, as big as they can be, and just enough around them. */
function singer({ narrow, rows }: LayoutScreen): LayoutTab[] {
  const r = Math.max(14, rows);
  const cells = narrow
    ? stack(0, 0, [
        [3, [["readoutSong", FULL]]],
        [4, [["songTime", 13], ["nextMarker", 11]]],
        [r - 7, [["lyrics", FULL]]],
      ])
    : stack(0, 0, [
        [4, [["readoutSong", 8], ["songTime", 6], ["nextMarker", 6], ["currentKey", 4]]],
        [r - 4, [["lyrics", FULL]]],
      ]);
  return [tab("singer", getRemoteStrings().layoutTabLyrics, cells)];
}

/** A screen to read from afar: nothing to touch. */
function stage({ narrow, rows }: LayoutScreen): LayoutTab[] {
  const r = Math.max(14, rows);
  let cells: Cell[];
  if (narrow) {
    const [song, now, next, bar, time, last] = shareRows(r, [3, 5, 5, 4, 4, 3]);
    cells = stack(0, 0, [
      [song, [["readoutSong", FULL]]],
      [now, [["currentMarker", FULL]]],
      [next, [["nextMarker", 13], ["countdownMarkerBars", 11]]],
      [bar, [["readoutBar", 13], ["currentKey", 11]]],
      [time, [["songTime", FULL]]],
      [last, [["nextSong", FULL]]],
    ]);
  } else {
    const [song, now, next, last] = shareRows(r, [3, 6, 5, 4]);
    cells = stack(0, 0, [
      [song, [["readoutSong", 14], ["currentKey", 5], ["readoutBpm", 5]]],
      [now, [["currentMarker", 14], ["readoutBar", 10]]],
      [next, [["nextMarker", 14], ["countdownMarkerBars", 10]]],
      [last, [["songTime", 12], ["nextSong", 12]]],
    ]);
  }
  return [tab("stage", getRemoteStrings().layoutTabStage, cells)];
}

/** Runs the show: transport, sections and songs, with the words at hand. */
function director({ narrow, rows }: LayoutScreen): LayoutTab[] {
  const texts = getRemoteStrings();
  const lyrics = tab("director-lyrics", texts.layoutTabLyrics, [["lyrics", 0, 0, FULL, Math.min(LAYOUT_MAX_ROWS, Math.max(14, rows))]]);
  if (narrow) {
    const r = Math.max(24, rows);
    return [
      tab(
        "director",
        texts.layoutTabLive,
        stack(0, 0, [
          [3, [["readoutSong", FULL]]],
          [4, [["transportButtons", FULL]]],
          [4, [["songTime", 13], ["nextMarker", 11]]],
          [r - 17, [["markerGrid", FULL]]],
          [6, [["jumpToSongButton", FULL]]],
        ]),
      ),
      lyrics,
    ];
  }
  const r = Math.max(20, rows);
  const left = 14;
  // A tall screen has room for the song's line of time above the sections.
  const timeline = r >= 34 ? 6 : 0;
  const top = 8 + timeline;
  return [
    tab("director", texts.layoutTabLive, [
      ...stack(0, 0, [
        [4, [["transportButtons", FULL]]],
        [4, [["readoutSong", 8], ["songTime", 6], ["nextMarker", 6], ["countdownMarkerBars", 4]]],
        ...(timeline ? ([[timeline, [["timeline", FULL]]]] as [number, [WidgetType, number][]][]) : []),
      ]),
      ...stack(0, top, [
        [r - top - 6, [["markerGrid", left]]],
        [6, [["deckVamp", 7], ["jumpToSongButton", left - 7]]],
      ]),
      ["lyrics", left, top, FULL - left, r - top],
    ]),
    tab("director-mixer", texts.defaultTabMixer, [["mixer", 0, 0, FULL, mixerRows(rows)]]),
  ];
}

const DRUMMER_BUTTONS = ["playButton", "stopButton", "clickButton", "guideButton"] as const;
/** The whole metronome panel in one column of a tablet, measured at 1024 px. */
const METRONOME_BESIDE_ROWS = 31;

/** Where we are, what comes next and the click. */
function drummer({ narrow, rows }: LayoutScreen): LayoutTab[] {
  const texts = getRemoteStrings();
  const r = Math.max(16, rows);
  const buttons = (width: number) =>
    DRUMMER_BUTTONS.map((type): [WidgetType, number] => [type, width / DRUMMER_BUTTONS.length]);
  // The settings go beside the readouts when the whole panel fits there.
  const beside = !narrow && rows >= METRONOME_BESIDE_ROWS;
  const width = beside ? 16 : FULL;
  let main: Cell[];
  if (narrow) {
    const [bar, now, next, song, time, tap] = shareRows(r, [5, 4, 4, 3, 3, 4]);
    main = stack(0, 0, [
      [bar, [["readoutBar", 14], ["readoutBpm", 10]]],
      [now, [["currentMarker", FULL]]],
      [next, [["nextMarker", 13], ["countdownMarkerBars", 11]]],
      [song, [["readoutSong", FULL]]],
      [time, [["songTime", FULL]]],
      [tap, buttons(FULL)],
    ]);
  } else {
    const half = width / 2;
    const [bar, now, next, song, tap] = shareRows(r, [6, 5, 5, 4, 5]);
    main = stack(0, 0, [
      [bar, [["readoutBar", half + 2], ["readoutBpm", half - 2]]],
      [now, [["currentMarker", width]]],
      [next, [["nextMarker", half], ["countdownMarkerBars", half]]],
      [song, [["readoutSong", half], ["songTime", half]]],
      [tap, buttons(width)],
    ]);
  }
  if (beside) {
    return [tab("drummer", texts.click, [...main, ["metronomeSettings", width, 0, FULL - width, Math.min(LAYOUT_MAX_ROWS, r)]])];
  }
  return [
    tab("drummer", texts.click, main),
    tab("drummer-metronome", texts.metronomeSettings, [
      ["metronomeSettings", 0, 0, FULL, DEFAULT_METRONOME_WIDGET_HEIGHT],
    ]),
  ];
}

function mixer({ rows }: LayoutScreen): LayoutTab[] {
  return [tab("mixer", getRemoteStrings().defaultTabMixer, [["mixer", 0, 0, FULL, mixerRows(rows)]])];
}

export function builtInLayout(id: BuiltInLayoutId, screen: LayoutScreen): RemoteLayout {
  if (id === "builtin-full") {
    const full = defaultLayout(screen.profile);
    const tabs = full.tabs.map(({ name, widgets }, index) =>
      tab(`full-${index}`, name, widgets.map(({ type, x, y, w, h }) => [type, x, y, w, h])),
    );
    return { ...full, tabs, activeTabId: tabs[0].id };
  }
  // No widget may be taller than the grid allows, and the ones that fill the
  // screen leave at least four rows for the others.
  const fitting = { ...screen, rows: Math.min(LAYOUT_MAX_ROWS + 4, Math.floor(screen.rows)) };
  const tabs = { "builtin-singer": singer, "builtin-stage": stage, "builtin-director": director, "builtin-drummer": drummer, "builtin-mixer": mixer }[id](fitting);
  return {
    version: LAYOUT_VERSION,
    tabs,
    activeTabId: tabs[0].id,
    presetProfile: screen.profile,
    placementMode: "free",
    tabHeightRem: DEFAULT_TAB_HEIGHT_REM,
  };
}
