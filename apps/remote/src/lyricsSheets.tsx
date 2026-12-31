/** The two dialogs of the lyrics widget: my chords (capo, key, spelling) and
 * the look of lyrics and chords. */
import type { CSSProperties } from "react";
import {
  CHART_FONTS,
  CHART_FONT_FAMILIES,
  CHORD_COLOR_SWATCHES,
  chartStyleVars,
  isDefaultChartStyle,
  type ChartFont,
  type ChartStyle,
  type ChordColor,
} from "@libretracks/shared/charts/chartStyle";
import { transposeChord } from "@libretracks/shared/charts/chordNotation";
import {
  MAX_CAPO,
  MAX_PERSONAL_TRANSPOSE,
  NO_CHORD_PREFS,
  personalChordShift,
  personalPrefersFlats,
  type AccidentalPreference,
  type ChordPrefs,
} from "@libretracks/shared/charts/personalChords";

import { getRemoteStrings } from "./i18n";
import type { PersonalChords } from "./lyricsPreferences";
import { Sheet } from "./sheet";

const STRINGS = getRemoteStrings();

const signed = (semitones: number) => (semitones > 0 ? `+${semitones}` : String(semitones).replace("-", "−"));

/** What is set for this song, for the toolbar ("Capo 2 +1"); "" if nothing. */
export function chordsButtonText({ capo, transpose }: ChordPrefs): string {
  return [capo ? `${STRINGS.lyricsCapo} ${capo}` : "", transpose ? signed(transpose) : ""].filter(Boolean).join(" ");
}

function Stepper({ label, value, display, min, max, onChange }: {
  label: string;
  value: number;
  display: string;
  min: number;
  max: number;
  onChange: (value: number) => void;
}) {
  return (
    <div className="lyrics-sheet-row" role="group" aria-label={label}>
      <span>{label}</span>
      <div className="lyrics-stepper">
        <button type="button" aria-label={`${label} −`} disabled={value <= min} onClick={() => onChange(value - 1)}>
          −
        </button>
        <output>{display}</output>
        <button type="button" aria-label={`${label} +`} disabled={value >= max} onClick={() => onChange(value + 1)}>
          +
        </button>
      </div>
    </div>
  );
}

function Choices<T extends string>({ label, value, options, onPick }: {
  label: string;
  value: string;
  options: readonly { value: T; text: string; style?: CSSProperties }[];
  onPick: (value: T) => void;
}) {
  return (
    <div className="lyrics-choices" role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="radio"
          aria-checked={option.value === value}
          className={option.value === value ? "is-active" : ""}
          style={option.style}
          onClick={() => onPick(option.value)}
        >
          {option.text}
        </button>
      ))}
    </div>
  );
}

const ACCIDENTALS: readonly { value: AccidentalPreference; text: string }[] = [
  { value: "auto", text: STRINGS.lyricsAccidentalsAuto },
  { value: "sharps", text: "♯" },
  { value: "flats", text: "♭" },
];

export function ChordsSheet({ songName, soundingKey, personal, onClose }: {
  songName: string;
  /** The key the song sounds in, already transposed; null if it has none. */
  soundingKey: string | null;
  personal: PersonalChords;
  onClose: () => void;
}) {
  const { prefs, accidentals, setPrefs, setAccidentals } = personal;
  const shift = personalChordShift(prefs);
  const readKey =
    soundingKey && shift
      ? transposeChord(soundingKey, shift, personalPrefersFlats(soundingKey, shift, accidentals))
      : null;
  return (
    <Sheet title={STRINGS.lyricsMyChords} onClose={onClose}>
      <div className="lyrics-sheet">
        <p>
          <strong>{songName}</strong>
          {soundingKey ? (
            <span className="lyrics-sheet-keys">
              {STRINGS.lyricsSoundsIn.replace("{key}", soundingKey)}
              {readKey ? ` · ${STRINGS.lyricsReadIn.replace("{key}", readKey)}` : ""}
            </span>
          ) : null}
        </p>
        <Stepper
          label={STRINGS.lyricsCapo}
          value={prefs.capo}
          display={String(prefs.capo)}
          min={0}
          max={MAX_CAPO}
          onChange={(capo) => setPrefs({ ...prefs, capo })}
        />
        <Stepper
          label={STRINGS.lyricsMyKey}
          value={prefs.transpose}
          display={signed(prefs.transpose)}
          min={-MAX_PERSONAL_TRANSPOSE}
          max={MAX_PERSONAL_TRANSPOSE}
          onChange={(transpose) => setPrefs({ ...prefs, transpose })}
        />
        <button
          type="button"
          className="lyrics-sheet-reset"
          disabled={!prefs.capo && !prefs.transpose}
          onClick={() => setPrefs(NO_CHORD_PREFS)}
        >
          {STRINGS.lyricsMyChordsReset}
        </button>
        <p className="lyrics-sheet-hint">{STRINGS.lyricsMyChordsHint}</p>
        <h2>{STRINGS.lyricsAccidentals}</h2>
        <Choices
          label={STRINGS.lyricsAccidentals}
          value={accidentals}
          options={ACCIDENTALS}
          onPick={setAccidentals}
        />
      </div>
    </Sheet>
  );
}

const FONT_NAMES = {
  inter: "Inter",
  grotesk: "Grotesk",
  system: STRINGS.lyricsFontSystem,
  serif: "Serif",
  mono: "Mono",
} as const;
const FONTS = CHART_FONTS.map((font) => ({
  value: font as ChartFont,
  text: FONT_NAMES[font],
  style: { fontFamily: CHART_FONT_FAMILIES[font] },
}));

export function LyricsStyleSheet({ style, onChange, onReset, onClose }: {
  style: ChartStyle;
  onChange: (patch: Partial<ChartStyle>) => void;
  onReset: () => void;
  onClose: () => void;
}) {
  const isCustom =
    style.chordColor.startsWith("#") && !(CHORD_COLOR_SWATCHES as readonly string[]).includes(style.chordColor);
  const swatch = (color: ChordColor, label: string, background: string) => (
    <button
      key={color}
      type="button"
      role="radio"
      aria-checked={style.chordColor === color}
      aria-label={label}
      title={label}
      className={`lyrics-swatch ${style.chordColor === color ? "is-active" : ""}`}
      style={{ background }}
      onClick={() => onChange({ chordColor: color })}
    />
  );
  return (
    <Sheet title={STRINGS.lyricsStyle} onClose={onClose}>
      <div className="lyrics-sheet">
        <div className="lyrics-sheet-preview" style={chartStyleVars(style)} aria-hidden="true">
          {[
            ["G", "La la "],
            ["D/F#", "la la la "],
            ["Em", "la"],
          ].map(([chord, text]) => (
            <span className="lyrics-segment" key={chord}>
              <span className="lyrics-chord">{chord}</span>
              <span className="lyrics-text">{text}</span>
            </span>
          ))}
        </div>
        <h2>{STRINGS.lyricsFont}</h2>
        <Choices
          label={STRINGS.lyricsFont}
          value={style.lyricFont}
          options={FONTS}
          onPick={(lyricFont) => onChange({ lyricFont })}
        />
        <h2>{STRINGS.lyricsChordFont}</h2>
        <Choices
          label={STRINGS.lyricsChordFont}
          value={style.chordFont}
          options={FONTS}
          onPick={(chordFont) => onChange({ chordFont })}
        />
        <label className="lyrics-sheet-row">
          <span>{STRINGS.lyricsChordBold}</span>
          <input
            type="checkbox"
            checked={style.chordBold}
            onChange={(event) => onChange({ chordBold: event.currentTarget.checked })}
          />
        </label>
        <h2>{STRINGS.lyricsChordColor}</h2>
        <div className="lyrics-swatches" role="radiogroup" aria-label={STRINGS.lyricsChordColor}>
          {swatch("default", STRINGS.lyricsColorDefault, "#f6a14c")}
          {swatch("accent", STRINGS.lyricsColorAccent, "var(--accent)")}
          {CHORD_COLOR_SWATCHES.map((color) => swatch(color, color, color))}
          <input
            type="color"
            className={`lyrics-swatch ${isCustom ? "is-active" : ""}`}
            aria-label={STRINGS.lyricsColorCustom}
            title={STRINGS.lyricsColorCustom}
            value={style.chordColor.startsWith("#") ? style.chordColor : "#f6a14c"}
            onChange={(event) => onChange({ chordColor: event.currentTarget.value.toLowerCase() as ChordColor })}
          />
        </div>
        <button
          type="button"
          className="lyrics-sheet-reset"
          disabled={isDefaultChartStyle(style)}
          onClick={onReset}
        >
          {STRINGS.lyricsStyleReset}
        </button>
      </div>
    </Sheet>
  );
}
