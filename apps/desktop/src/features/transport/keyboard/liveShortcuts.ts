import type { AppSettings } from "@libretracks/shared/models";

import type { ShortcutActionId } from "./actions";

type GlobalJumpMode = AppSettings["globalJumpMode"];

/** What the on-screen buttons of the same actions run; the panel passes
 * them so a key and its button never differ. */
export type LiveControls = {
  previousSong: () => void;
  nextSong: () => void;
  toggleVamp: () => void;
  toggleMetronome: () => void;
  toggleVoiceGuide: () => void;
  setMarkerJumpMode: (mode: GlobalJumpMode) => void;
  createMarkerAtPlayhead: () => void;
};

type Handler = (event: KeyboardEvent) => void;

export type LiveShortcutId = Extract<
  ShortcutActionId,
  `live.${string}` | "edit.createMarker"
>;

/** The live actions that also have a MIDI binding (vamp, click, guide…). A
 * held key fires once: most of these are toggles. */
export function createLiveShortcutHandlers(
  getControls: () => LiveControls | undefined,
): Record<LiveShortcutId, Handler> {
  const once =
    (run: (controls: LiveControls) => void): Handler =>
    (event) => {
      event.preventDefault();
      const controls = getControls();
      if (!event.repeat && controls) run(controls);
    };
  const jumpMode = (mode: GlobalJumpMode) =>
    once((controls) => controls.setMarkerJumpMode(mode));

  return {
    "live.previousSong": once((controls) => controls.previousSong()),
    "live.nextSong": once((controls) => controls.nextSong()),
    "live.toggleVamp": once((controls) => controls.toggleVamp()),
    "live.toggleMetronome": once((controls) => controls.toggleMetronome()),
    "live.toggleVoiceGuide": once((controls) => controls.toggleVoiceGuide()),
    "live.markerJumpImmediate": jumpMode("immediate"),
    "live.markerJumpAfterBars": jumpMode("after_bars"),
    "live.markerJumpNextMarker": jumpMode("next_marker"),
    "live.markerJumpNextSection": jumpMode("next_section"),
    "live.markerJumpNextCue": jumpMode("next_cue"),
    "edit.createMarker": once((controls) => controls.createMarkerAtPlayhead()),
  };
}
