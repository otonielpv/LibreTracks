import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { TransposeKeySelect, transposeKeyChoices } from "./TransposeKeySelect";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const select = () => screen.getByRole("combobox") as HTMLSelectElement;
const optionLabels = () => [...select().options].map((option) => option.text);

describe("transposeKeyChoices", () => {
  it("reaches every key by the shortest shift from the original one", () => {
    expect(transposeKeyChoices("C")).toEqual([
      { key: "C", semitones: 0 },
      { key: "C#", semitones: 1 },
      { key: "D", semitones: 2 },
      { key: "D#", semitones: 3 },
      { key: "E", semitones: 4 },
      { key: "F", semitones: 5 },
      { key: "F#", semitones: -6 },
      { key: "G", semitones: -5 },
      { key: "G#", semitones: -4 },
      { key: "A", semitones: -3 },
      { key: "A#", semitones: -2 },
      { key: "B", semitones: -1 },
    ]);
  });

  it("offers minor keys to a minor song", () => {
    const choices = transposeKeyChoices("Am");
    expect(choices).toHaveLength(12);
    expect(choices.every((choice) => choice.key.endsWith("m"))).toBe(true);
    expect(choices).toContainEqual({ key: "Cm", semitones: 3 });
  });

  it("understands a key written with flats", () => {
    expect(transposeKeyChoices("Bb")).toContainEqual({ key: "C", semitones: 2 });
  });

  it("has nothing to offer without a readable key", () => {
    expect(transposeKeyChoices(null)).toEqual([]);
    expect(transposeKeyChoices("Sol")).toEqual([]);
  });
});

describe("TransposeKeySelect", () => {
  it("picking a key sends its semitones, counted from the original key", () => {
    const onChange = vi.fn();
    render(<TransposeKeySelect songKey="C" semitones={2} onChange={onChange} />);
    expect(select().value).toBe("D");
    fireEvent.change(select(), { target: { value: "G" } });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(-5);
  });

  it("the current key shows the shift in use, even in the other octave", () => {
    render(<TransposeKeySelect songKey="C" semitones={7} onChange={() => undefined} />);
    expect(select().value).toBe("G");
    expect(optionLabels()).toContain("G (+7)");
    expect(optionLabels()).toContain("A (-3)");
  });

  it("can be disabled", () => {
    render(<TransposeKeySelect songKey="C" semitones={0} disabled onChange={() => undefined} />);
    expect(select().disabled).toBe(true);
  });

  it("is not there for a song without a key", () => {
    render(<TransposeKeySelect songKey={null} semitones={2} onChange={() => undefined} />);
    expect(screen.queryByRole("combobox")).toBeNull();
  });
});
