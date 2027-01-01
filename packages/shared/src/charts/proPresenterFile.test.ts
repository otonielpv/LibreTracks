import { describe, expect, it } from "vitest";

import type { ProjectionSong } from "./projection";
import { proPresenterFile } from "./proPresenterFile";

type Field = { field: number; value: number; body: Uint8Array };

/** The protobuf fields of a message; `body` only for the length-delimited. */
function read(bytes: Uint8Array): Field[] {
  const fields: Field[] = [];
  let at = 0;
  const varint = () => {
    let value = 0;
    for (let scale = 1; ; scale *= 128) {
      const byte = bytes[at++];
      value += (byte & 0x7f) * scale;
      if (byte < 0x80) return value;
    }
  };
  while (at < bytes.length) {
    const key = varint();
    const wire = key % 8;
    const value = wire === 0 || wire === 2 ? varint() : 0;
    const size = wire === 2 ? value : wire === 1 ? 8 : wire === 5 ? 4 : 0;
    fields.push({ field: Math.floor(key / 8), value, body: bytes.subarray(at, at + size) });
    at += size;
  }
  expect(at).toBe(bytes.length);
  return fields;
}

const inside = (bytes: Uint8Array, ...path: number[]): Uint8Array[] =>
  path.reduce<Uint8Array[]>(
    (found, field) => found.flatMap((body) => read(body).filter((entry) => entry.field === field).map(({ body }) => body)),
    [bytes],
  );
const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);

const song: ProjectionSong = {
  parts: [
    { name: "Verso 1", slides: [["Señor {x}", "b\\c"], ["tres"]] },
    { name: "Coro", slides: [["🎵"]] },
  ],
  order: [0, 1, 0],
};

describe("a song as a ProPresenter file", () => {
  let next = 0;
  const file = proPresenterFile("Día ñ", song, () => `id-${(next += 1)}`);

  it("has the title, a group per part with its slides, and the order with its repeats", () => {
    expect(inside(file, 3).map(text)).toEqual(["Día ñ"]);
    const groups = inside(file, 12);
    expect(groups.map((group) => text(inside(group, 1, 2)[0]))).toEqual(["Verso 1", "Coro"]);
    expect(groups.map((group) => inside(group, 2).length)).toEqual([2, 1]);
    const ids = groups.map((group) => text(inside(group, 1, 1, 1)[0]));
    expect(inside(file, 11, 3, 1).map(text)).toEqual([ids[0], ids[1], ids[0]]);
    expect(text(inside(file, 10, 1)[0])).toBe(text(inside(file, 11, 1, 1)[0]));
    expect(inside(file, 12, 2, 1).map(text)).toEqual(inside(file, 13, 1, 1).map(text));
  });

  it("writes each slide's lines as RTF, with accents, markup and emoji escaped", () => {
    const slides = inside(file, 13, 10, 23, 2, 1, 1, 1, 13, 5).map(text);
    expect(slides).toHaveLength(3);
    expect(slides[0]).toContain("Se\\uc0\\u241 or \\{x\\}\\par");
    expect(slides[0].endsWith("b\\\\c}")).toBe(true);
    expect(slides[2]).toContain("\\uc0\\u-10180 \\uc0\\u-8267 ");
  });

  it("never gives two files the same id", () => {
    const id = () => text(inside(proPresenterFile("x", song), 2, 1)[0]);
    expect(id()).toMatch(/^[0-9A-F]{8}-[0-9A-F]{4}-4[0-9A-F]{3}-[89AB][0-9A-F]{3}-[0-9A-F]{12}$/);
    expect(id()).not.toBe(id());
  });
});
