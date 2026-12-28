import { TRACK_FADER_SCALE } from "@libretracks/shared/faderScale";

import { NumberInput } from "../../../shared/NumberInput";
import { VolumeDbField } from "../../../shared/VolumeDbField";
import type { AutomationActionSummary } from "../desktopApi";

type SongVolumeAction = Extract<AutomationActionSummary, { type: "setSongVolume" }>;

/** The song is always the one the cue sits in, so there is no song to pick. */
export function SongVolumeActionEditor({
  action,
  t,
  onChange,
}: {
  action: SongVolumeAction;
  t: (key: string, options?: Record<string, unknown>) => string;
  onChange: (next: AutomationActionSummary) => void;
}) {
  return (
    <div className="lt-automation-song-volume">
      <div className="lt-settings-field">
        <span className="lt-settings-field-label">{t("transport.automation.songVolumeLabel")}</span>
        <small className="lt-settings-field-hint">{t("transport.automation.songVolumeHint")}</small>
        <VolumeDbField
          gain={action.volume}
          scale={TRACK_FADER_SCALE}
          ariaLabel={t("transport.automation.songVolumeLabel")}
          onChange={(volume) => onChange({ ...action, volume })}
        />
      </div>
      <label className="lt-settings-field is-inline">
        <span>
          <span className="lt-settings-field-label">{t("transport.automation.smoothingSeconds")}</span>
          <small className="lt-settings-field-hint">{t("transport.automation.immediateHint")}</small>
        </span>
        <NumberInput
          min={0}
          step={0.1}
          value={action.rampSeconds ?? 0}
          onChange={(seconds) => onChange({ ...action, rampSeconds: seconds > 0 ? seconds : null })}
        />
      </label>
    </div>
  );
}
