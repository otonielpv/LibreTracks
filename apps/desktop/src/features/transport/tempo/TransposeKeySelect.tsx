import { useTranslation } from "react-i18next";
import {
  SONG_KEY_OPTIONS,
  formatSongKey,
  formatTransposeSemitones,
  parseSongKey,
  transposeKey,
} from "@libretracks/shared/models";

import { shortestShift } from "../medley/medleyKeys";

export type TransposeKeyChoice = { key: string; semitones: number };

/**
 * The twelve keys a song can be transposed to (same mode as the original:
 * transposing never turns major into minor), each with the shortest shift
 * from the original key. Empty when the song has no readable key.
 */
export function transposeKeyChoices(songKey: string | null | undefined): TransposeKeyChoice[] {
  const original = parseSongKey(songKey);
  if (!original) return [];
  return SONG_KEY_OPTIONS.slice(0, 12).map((_, semitone) => ({
    key: formatSongKey({ semitone, minor: original.minor }),
    semitones: shortestShift(original.semitone, semitone),
  }));
}

type TransposeKeySelectProps = {
  /** The song's original key; without one there is nothing to pick from. */
  songKey: string | null | undefined;
  /** The transpose shown next to it (pending or sounding one included). */
  semitones: number;
  disabled?: boolean;
  className?: string;
  onChange: (semitones: number) => void;
};

/** Transpose by target key, next to the semitone stepper: same value, same
 * handler, chosen by name. */
export function TransposeKeySelect({
  songKey,
  semitones,
  disabled,
  className,
  onChange,
}: TransposeKeySelectProps) {
  const { t } = useTranslation();
  const choices = transposeKeyChoices(songKey);
  if (choices.length === 0) return null;
  const currentKey = transposeKey(songKey, semitones) ?? "";

  return (
    <select
      className={className}
      value={currentKey}
      disabled={disabled}
      aria-label={t("timelineToolbar.regionTransposeKeyAria")}
      title={t("timelineToolbar.regionTransposeKeyAria")}
      onChange={(event) => {
        const choice = choices.find((candidate) => candidate.key === event.target.value);
        if (choice) onChange(choice.semitones);
      }}
    >
      {choices.map((choice) => (
        <option key={choice.key} value={choice.key}>
          {/* The key in use shows the shift in use: +7 stays +7, not −5. */}
          {`${choice.key} (${formatTransposeSemitones(
            choice.key === currentKey ? semitones : choice.semitones,
          )})`}
        </option>
      ))}
    </select>
  );
}
