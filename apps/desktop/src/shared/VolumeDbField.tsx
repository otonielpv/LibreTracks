import { useRef } from "react";
import {
  DB_FLOOR,
  dbToGain,
  dbToPosition,
  gainToDb,
  positionToDb,
  type FaderScale,
} from "@libretracks/shared/faderScale";

import { NumberInput } from "./NumberInput";

type VolumeDbFieldProps = {
  /** Linear gain, 1 = 0 dB. */
  gain: number;
  scale: FaderScale;
  ariaLabel: string;
  onChange: (gain: number) => void;
  /** The value to keep: the fader let go, a typed number, a double click.
   * `onChange` is every step on the way. */
  onCommit?: (gain: number) => void;
};

/** The 0 dB magnet: only a couple of pixels. The mixers' (3 % of the travel)
 * would swallow everything within ±2.4 dB, and small corrections are what
 * this field is for. */
const UNITY_SNAP_DB = 0.3;

/** One decimal, and the fader's floor reads as the floor instead of −∞. */
function shownDb(gain: number): number {
  const db = Math.max(DB_FLOOR, gainToDb(gain));
  return Math.round(db * 10) / 10 + 0;
}

/**
 * A volume as a console fader plus its dB, which can be typed. Double click
 * goes back to 0 dB. The bottom of the fader (−60 dB) is silence.
 */
export function VolumeDbField({ gain, scale, ariaLabel, onChange, onCommit }: VolumeDbFieldProps) {
  // The release can come before the last step is rendered.
  const latest = useRef(gain);
  latest.current = gain;
  // The magnet is for the hand: with the arrow keys it would never let go.
  const dragging = useRef(false);
  const change = (next: number) => {
    latest.current = next;
    onChange(next);
  };
  const commit = () => {
    dragging.current = false;
    onCommit?.(latest.current);
  };
  return (
    <span className="lt-volume-db-field">
      <input
        type="range"
        className="lt-fader is-volume"
        min={0}
        max={1}
        step={0.001}
        value={dbToPosition(gainToDb(gain), scale)}
        aria-label={ariaLabel}
        aria-valuetext={`${shownDb(gain)} dB`}
        onChange={(event) => {
          const db = positionToDb(Number(event.target.value), scale);
          change(dbToGain(dragging.current && Math.abs(db) <= UNITY_SNAP_DB ? 0 : db));
        }}
        onPointerDown={() => {
          dragging.current = true;
        }}
        onPointerUp={commit}
        onPointerCancel={commit}
        onKeyUp={commit}
        onDoubleClick={() => {
          change(1);
          commit();
        }}
      />
      <NumberInput
        className="lt-volume-db-field__value"
        aria-label={`${ariaLabel} (dB)`}
        min={DB_FLOOR}
        max={scale.maxDb}
        step={0.5}
        value={shownDb(gain)}
        onChange={(db) => {
          change(dbToGain(db));
          commit();
        }}
      />
      <span className="lt-volume-db-field__unit">dB</span>
    </span>
  );
}
