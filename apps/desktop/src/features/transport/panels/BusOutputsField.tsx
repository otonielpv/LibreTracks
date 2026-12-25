import type { AppSettings } from "@libretracks/shared/models";
import { useTranslation } from "react-i18next";

import { formatAudioRouteLabel } from "../helpers";
import { busOutputChoices, type BusOutputChoices } from "./busOutputs";

export type BusOutputsPatch = Partial<Pick<AppSettings, "masterOutput" | "monitorOutput">>;

type BusOutputsFieldProps = {
  masterOutput: string;
  monitorOutput: string;
  /** Applied channels of the open device, not the draft being ticked. */
  enabledChannels: readonly number[];
  disabled?: boolean;
  onChange: (patch: BusOutputsPatch) => void;
};

/** Which physical outputs the Master and the Monitor play on. */
export function BusOutputsField({
  masterOutput,
  monitorOutput,
  enabledChannels,
  disabled = false,
  onChange,
}: BusOutputsFieldProps) {
  const { t } = useTranslation();
  const { master, monitor } = busOutputChoices(enabledChannels, masterOutput, monitorOutput);

  const options = (value: string, choices: BusOutputChoices) => (
    <>
      <option value="auto">
        {choices.automatic
          ? t("transport.settingsModal.busOutputAuto", {
              output: formatAudioRouteLabel(choices.automatic, t),
            })
          : t("transport.settingsModal.busOutputAutoMaster")}
      </option>
      {choices.unavailable ? (
        <option value={value}>
          {t("transport.settingsModal.busOutputUnavailable", {
            output: formatAudioRouteLabel(value, t),
          })}
        </option>
      ) : null}
      {choices.options.map((route) => (
        <option key={route} value={route}>
          {formatAudioRouteLabel(route, t)}
        </option>
      ))}
    </>
  );

  return (
    <>
      <label className="lt-settings-field">
        <span className="lt-settings-field-label">
          {t("transport.settingsModal.masterOutput")}
        </span>
        <select
          value={masterOutput}
          disabled={disabled}
          onChange={(event) => onChange({ masterOutput: event.target.value })}
        >
          {options(masterOutput, master)}
        </select>
        <small>{t("transport.settingsModal.masterOutputHint")}</small>
      </label>
      <label className="lt-settings-field">
        <span className="lt-settings-field-label">
          {t("transport.settingsModal.monitorOutput")}
        </span>
        <select
          value={monitorOutput}
          disabled={disabled}
          onChange={(event) => onChange({ monitorOutput: event.target.value })}
        >
          {options(monitorOutput, monitor)}
        </select>
        <small>
          {t(
            monitor.automatic
              ? "transport.settingsModal.monitorOutputHint"
              : "transport.settingsModal.monitorOutputNeedsChannels",
          )}
        </small>
      </label>
    </>
  );
}
