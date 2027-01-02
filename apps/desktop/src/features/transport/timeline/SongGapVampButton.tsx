import { useTranslation } from "react-i18next";

import { useTransportStore } from "../store";
import "./SongGapVampButton.css";

type SongGapVampButtonProps = {
  enabled: boolean;
  onChange: (next: boolean) => void;
};

/**
 * «Vamp entre canciones» in the transport bar, the one place every view
 * shares. Its other toggle sits inside the vamp settings, often folded away,
 * and the stop at the end of a song read as an unwanted pause. Outlined while
 * on, filled and pulsing while the vamp holds waiting for Play.
 */
export function SongGapVampButton({ enabled, onChange }: SongGapVampButtonProps) {
  const { t } = useTranslation();
  const holding = useTransportStore((state) => state.playback?.songGapVamp === true);

  return (
    <button
      type="button"
      className={`lt-song-gap-button${enabled ? " is-on" : ""}${holding ? " is-holding" : ""}`}
      aria-label={t("transport.settingsModal.vampBetweenSongs")}
      aria-pressed={enabled}
      title={holding ? t("songGapVamp.holding") : t("songGapVamp.title")}
      onClick={() => onChange(!enabled)}
    >
      <span className="material-symbols-outlined" aria-hidden="true">all_inclusive</span>
    </button>
  );
}
