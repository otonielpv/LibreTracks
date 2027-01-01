import type { ProjectionSong } from "./projection";

/**
 * A song as a ProPresenter 7+ presentation (`.pro`): a group per part, its
 * slides and the order it is sung. Pure.
 *
 * Renewed Vision does not document the format: it is a protobuf whose field
 * numbers come from greyshirtguy/ProPresenter7-Proto, and the slide (text box,
 * RTF, the values ProPresenter itself writes) from De-Fontein/pco-song-checker,
 * which opens its files in ProPresenter 22. Both MIT: THIRD-PARTY-NOTICES.md.
 */

type Bytes = number[];

function varint(value: number): Bytes {
  const out: Bytes = [];
  let rest = value;
  while (rest > 0x7f) {
    out.push((rest % 128) | 0x80);
    rest = Math.floor(rest / 128);
  }
  out.push(rest);
  return out;
}

const int = (field: number, value: number): Bytes => [...varint(field * 8), ...varint(value)];

function double(field: number, value: number): Bytes {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, value, true);
  return [...varint(field * 8 + 1), ...new Uint8Array(view.buffer)];
}

function float(field: number, value: number): Bytes {
  const view = new DataView(new ArrayBuffer(4));
  view.setFloat32(0, value, true);
  return [...varint(field * 8 + 5), ...new Uint8Array(view.buffer)];
}

/** A nested message (or any bytes): its fields, in number order. */
function message(field: number, ...fields: Bytes[]): Bytes {
  const body = fields.flat();
  return [...varint(field * 8 + 2), ...varint(body.length), ...body];
}

const string = (field: number, value: string): Bytes => message(field, [...new TextEncoder().encode(value)]);
const uuid = (field: number, value: string): Bytes => message(field, string(1, value));

const NO_ID = "00000000-0000-0000-0000-000000000000";
const WIDTH = 1920;
const HEIGHT = 1080;
const MARGIN = 120;
const FONT_SIZE = 75;

const color = (field: number, red: number, green: number, blue: number): Bytes =>
  message(field, ...[red, green, blue].map((value, at) => (value ? float(at + 1, value) : [])), float(4, 1));

const shadow = (field: number): Bytes =>
  message(field, double(2, 315), double(3, 5), double(4, 5), color(5, 0, 0, 0), double(6, 0.75));

const point = (field: number, x: number, y: number): Bytes =>
  message(field, x ? double(1, x) : [], y ? double(2, y) : []);

const corner = (x: number, y: number): Bytes => message(2, point(1, x, y), point(2, x, y), point(3, x, y));

/** RTF is ASCII: anything else goes as `\uN`, a signed UTF-16 unit. */
function rtfLine(line: string): string {
  return Array.from({ length: line.length }, (_, at) => {
    const unit = line.charCodeAt(at);
    if (unit >= 0x80) return `\\uc0\\u${unit > 0x7fff ? unit - 0x10000 : unit} `;
    if (unit < 0x20) return " ";
    return "\\{}".includes(line[at]) ? `\\${line[at]}` : line[at];
  }).join("");
}

const PARAGRAPH =
  "\\pard\\li0\\fi0\\ri0\\qc\\sb0\\sa0\\sl240\\slmult1\\slleading0\\f0\\b\\i0\\ul0\\strike0" +
  `\\fs${FONT_SIZE * 2}\\expnd0\\expndtw0\\CocoaLigature1\\cf1\\strokewidth0\\strokec1\\nosupersub\\ulc0\\highlight2\\cb2 `;

function rtf(lines: readonly string[]): Bytes {
  const text =
    "{\\rtf0\\ansi\\ansicpg1252{\\fonttbl\\f0\\fnil Arial-BoldMT;}" +
    "{\\colortbl;\\red255\\green255\\blue255;\\red255\\green255\\blue255;}" +
    "{\\*\\expandedcolortbl;\\csgenericrgb\\c100000\\c100000\\c100000\\c100000;\\csgenericrgb\\c100000\\c100000\\c100000\\c0;}" +
    "{\\*\\listtable}{\\*\\listoverridetable}\\uc1\\paperw32761\\margl0\\margr0\\margt0\\margb0" +
    `${PARAGRAPH}${lines.map(rtfLine).join(`\\par${PARAGRAPH}`)}}`;
  return Array.from(text, (char) => char.charCodeAt(0));
}

function font(field: number, size?: number): Bytes {
  return message(
    field,
    string(1, "Arial-BoldMT"),
    size ? double(2, size) : [],
    int(8, 1),
    string(9, "Arial"),
    string(10, "Bold"),
  );
}

/** What ProPresenter notes for each line: where it starts and ends, and its font. */
function lineAttributes(lines: readonly string[]): Bytes {
  let start = 0;
  return lines.flatMap((line) => {
    const end = start + line.length;
    const range = message(1, start ? int(1, start) : [], int(2, end));
    start = end + 1;
    return message(13, range, font(12));
  });
}

function textBox(lines: readonly string[], id: string): Bytes {
  const attributes = message(
    3,
    font(1, FONT_SIZE),
    color(3, 1, 1, 1),
    // Centred (2), single spacing.
    message(6, int(1, 2), double(5, 1), message(13)),
    color(12, 1, 1, 1),
    lineAttributes(lines),
  );
  const element = message(
    1,
    uuid(1, id),
    string(2, "Text"),
    message(
      3,
      point(1, MARGIN, MARGIN),
      message(2, double(1, WIDTH - MARGIN * 2), double(2, HEIGHT - MARGIN * 2)),
    ),
    double(5, 1),
    message(8, int(1, 1), corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1), message(3, int(1, 1))),
    message(9, color(1, 0.11764705926179886, 0.5647059082984924, 1)),
    message(10, double(2, 3), color(3, 1, 1, 1)),
    shadow(11),
    message(12, double(2, 0.05)),
    message(
      13,
      attributes,
      shadow(4),
      message(5, rtf(lines)),
      // In the middle of the box (1), not at its top.
      int(6, 1),
      message(8),
      string(11, "  •  "),
      message(12, color(3, 0, 0, 0)),
    ),
    message(14),
  );
  return message(1, element, int(4, 3), message(9, double(2, 0.5), int(3, 1), double(4, 0.06104702554583223)));
}

function cue(id: string, lines: readonly string[], newId: () => string): Bytes {
  const slide = message(
    1,
    textBox(lines, newId()),
    color(5, 0, 0, 0),
    message(6, double(1, WIDTH), double(2, HEIGHT)),
    uuid(7, newId()),
  );
  // 11 = an action that shows a presentation slide.
  const action = message(10, uuid(1, newId()), message(3), int(6, 1), int(9, 11), message(23, message(2, slide)));
  return message(13, uuid(1, id), uuid(4, NO_ID), int(5, 1), uuid(6, NO_ID), message(8), action, int(12, 1));
}

function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("").toUpperCase();
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join("-");
}

/** New ids each time: two files are never taken for the same presentation. */
export function proPresenterFile(title: string, song: ProjectionSong, newId: () => string = randomId): Uint8Array {
  const groups = song.parts.map(({ name, slides }) => ({
    id: newId(),
    name,
    cues: slides.map((lines) => ({ id: newId(), lines })),
  }));
  const arrangement = newId();
  return Uint8Array.from(
    [
      uuid(2, newId()),
      string(3, title),
      message(8),
      uuid(10, arrangement),
      message(
        11,
        uuid(1, arrangement),
        string(2, "LibreTracks"),
        ...song.order.map((part) => uuid(3, groups[part].id)),
      ),
      // No colour: ProPresenter gives each group the one set up for its name.
      ...groups.map(({ id, name, cues }) =>
        message(12, message(1, uuid(1, id), string(2, name), message(4)), ...cues.map((slide) => uuid(2, slide.id))),
      ),
      ...groups.flatMap(({ cues }) => cues.map(({ id, lines }) => cue(id, lines, newId))),
      message(14, string(3, title)),
      message(17, double(5, 300)),
    ].flat(),
  );
}
