import { NumberInput } from "../../../shared/NumberInput";
import type { AutomationActionSummary } from "../desktopApi";

type VampAction = Extract<AutomationActionSummary, { type: "startVamp" }>;

const DEFAULT_BARS = 4;
/** Same limit as the backend (`MAX_VAMP_CUE_BARS`). */
const MAX_BARS = 64;

export function isValidVampAction(action: VampAction): boolean {
  return (
    action.bars == null ||
    (Number.isInteger(action.bars) && action.bars >= 1 && action.bars <= MAX_BARS)
  );
}

/** What the cue loops: its whole section, or a number of bars from the cue. */
export function VampActionEditor({
  action,
  t,
  onChange,
}: {
  action: VampAction;
  t: (key: string, options?: Record<string, unknown>) => string;
  onChange: (next: AutomationActionSummary) => void;
}) {
  return (
    <div className="lt-automation-action-fields">
      <label className="lt-settings-field">
        <span className="lt-settings-field-label">{t("transport.automation.vampLoops")}</span>
        <small className="lt-settings-field-hint">{t("transport.automation.vampHint")}</small>
        <select
          value={action.bars == null ? "section" : "bars"}
          onChange={(event) =>
            onChange(
              event.target.value === "bars"
                ? { type: "startVamp", bars: DEFAULT_BARS }
                : { type: "startVamp" },
            )
          }
        >
          <option value="section">{t("transport.automation.vampSection")}</option>
          <option value="bars">{t("transport.automation.vampBars")}</option>
        </select>
      </label>
      {action.bars != null ? (
        <label className="lt-settings-field">
          <span className="lt-settings-field-label">{t("transport.automation.vampBarsCount")}</span>
          <NumberInput
            integer
            min={1}
            max={MAX_BARS}
            step={1}
            value={action.bars}
            onChange={(bars) => onChange({ type: "startVamp", bars })}
          />
        </label>
      ) : null}
    </div>
  );
}
