import { useTranslation } from "react-i18next";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { SceneMenuButton } from "../scenes/SceneMenuButton";
import { SetlistEditButton } from "./SetlistEditDrawer";
import { useTimelineUIStore } from "../uiStore";
import { useSetlistStore } from "./setlistStore";
import type { SetlistLayoutClass } from "./useSetlistLayout";

/** Ocultar o mostrar las barras superiores (modo enfoque, para directo). */
function FocusModeButton() {
  const { t } = useTranslation();
  const focusMode = useTimelineUIStore((state) => state.focusMode);
  const setFocusMode = useTimelineUIStore((state) => state.setFocusMode);
  return (
    <button
      type="button"
      className={`lt-setlist-pane-toggle${focusMode ? " is-active" : ""}`}
      aria-pressed={focusMode}
      title={t(focusMode ? "setlistView.focus.exitTitle" : "setlistView.focus.enterTitle")}
      onClick={() => setFocusMode(!focusMode)}
    >
      <span className="material-symbols-outlined" aria-hidden="true">
        {focusMode ? "close_fullscreen" : "open_in_full"}
      </span>
      {t(focusMode ? "setlistView.focus.exit" : "setlistView.focus.enter")}
    </button>
  );
}

/** The view buttons (Mix/Song on the phone, Lyrics, Edit). The Setlist puts
 * them in the song row, the waveform's dock or the console's rail. */
export function SetlistPaneButtons({
  layout,
  lyricsActive,
  lyricsPane,
}: {
  layout: SetlistLayoutClass;
  /** Lyrics are showing, beside the song or as the phone's pane. */
  lyricsActive: boolean;
  lyricsPane: boolean;
}) {
  const { t } = useTranslation();
  const shortPane = useSetlistStore((state) => state.shortPane);
  const setShortPane = useSetlistStore((state) => state.setShortPane);
  const lyricsOpenSetting = useSetlistStore((state) => state.lyricsOpen);
  const setLyricsOpen = useSetlistStore((state) => state.setLyricsOpen);
  const lyricsSide = useSetlistStore((state) => state.lyricsSide);
  const setLyricsSide = useSetlistStore((state) => state.setLyricsSide);
  return (
    <>
      {layout === "short" && lyricsPane ? (
        // Beside the lyrics, as in Live: the waveform or the mixer (tap the
        // lit one again for the lyrics alone).
        ([
          ["song", "graphic_eq", "setlistView.lyrics.sideSong", "setlistView.lyrics.sideSongTitle"],
          ["mixer", "tune", "setlistView.lyrics.sideMixer", "setlistView.lyrics.sideMixerTitle"],
        ] as const).map(([side, icon, label, title]) => (
          <button
            key={side}
            type="button"
            className={`lt-setlist-pane-toggle${lyricsSide === side ? " is-active" : ""}`}
            aria-pressed={lyricsSide === side}
            title={t(title)}
            onClick={() => setLyricsSide(lyricsSide === side ? "none" : side)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">{icon}</span>
            {t(label)}
          </button>
        ))
      ) : layout === "short" ? (
        <button
          type="button"
          // A way to the other view, not a state: it is never lit (lit, «Mix»
          // read as if the mixer were what you were looking at).
          className="lt-setlist-pane-toggle"
          title={t(shortPane === "song" ? "setlistView.pane.showMixerTitle" : "setlistView.pane.showSongTitle")}
          onClick={() => setShortPane(shortPane === "song" ? "mixer" : "song")}
        >
          <span className="material-symbols-outlined" aria-hidden="true">
            {shortPane === "song" ? "tune" : "graphic_eq"}
          </span>
          {t(shortPane === "song" ? "setlistView.pane.mixer" : "setlistView.pane.song")}
        </button>
      ) : null}
      {FEATURE_FLAGS.lyrics ? (
        <button
          type="button"
          className={`lt-setlist-pane-toggle${lyricsActive ? " is-active" : ""}`}
          aria-pressed={lyricsActive}
          title={t("setlistView.lyrics.toggleTitle")}
          onClick={() => {
            if (layout === "short") {
              const store = useSetlistStore.getState();
              if (lyricsPane) store.closeShortLyrics();
              else store.openShortLyrics();
            }
            else setLyricsOpen(!lyricsOpenSetting);
          }}
        >
          <span className="material-symbols-outlined" aria-hidden="true">lyrics</span>
          {t("setlistView.lyrics.button")}
        </button>
      ) : null}
      <FocusModeButton />
      <SetlistEditButton />
      {/* A phone: the scenes fold into one button here, out of the mixer's height. */}
      {layout === "short" ? <SceneMenuButton className="lt-setlist-pane-toggle" /> : null}
    </>
  );
}
