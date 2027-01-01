import type { ProjectionSong } from "./projection";
import { canonicalLabel } from "./sectionVocab";

/**
 * A song's lyrics as a file the projection programs import: OpenLyrics, which
 * keeps the sections, or plain text, which only keeps the slides. Pure.
 */

/** OpenLyrics' verse letters; any other kind is `o`. */
const VERSE_LETTERS: Readonly<Record<string, string>> = {
  verse: "v",
  chorus: "c",
  refrain: "c",
  bridge: "b",
  pre_chorus: "p",
  intro: "i",
  outro: "e",
  ending: "e",
};

/** A verse name for each part (`v1`, `c2`…), never the same twice: OpenLP
 * would join both lyrics. The numbers written in the names are kept; the
 * rest take the free ones. */
function verseNames(names: readonly string[]): string[] {
  const labels = names.map((name) => {
    const meaning = canonicalLabel(name, "free");
    return { letter: VERSE_LETTERS[meaning?.kind ?? ""] ?? "o", number: meaning?.number ?? null };
  });
  const taken = new Set<string>();
  const found = labels.map(({ letter, number }) => {
    const name = `${letter}${number}`;
    if (number === null || taken.has(name)) return null;
    taken.add(name);
    return name;
  });
  return found.map((name, index) => {
    if (name) return name;
    const { letter } = labels[index];
    let number = 1;
    while (taken.has(`${letter}${number}`)) number += 1;
    taken.add(`${letter}${number}`);
    return `${letter}${number}`;
  });
}

/** XML text: the markup escaped and the characters XML forbids dropped. */
function escapeXml(text: string): string {
  return text
    .replace(/[^\t\n\r\u{20}-\u{D7FF}\u{E000}-\u{FFFD}\u{10000}-\u{10FFFF}]/gu, "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/** OpenLyrics 0.8 (OpenLP). One `<lines>` per slide. */
export function openLyricsXml(title: string, song: ProjectionSong): string {
  const names = verseNames(song.parts.map((part) => part.name));
  const verses = song.parts.map(({ slides }, index) => {
    const lines = slides.map((slide, at) => {
      const more = at < slides.length - 1 ? ' break="optional"' : "";
      return `      <lines${more}>${slide.map(escapeXml).join("<br/>")}</lines>`;
    });
    return [`    <verse name="${names[index]}">`, ...lines, "    </verse>"].join("\n");
  });
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<song xmlns="http://openlyrics.info/namespace/2009/song" version="0.8">',
    "  <properties>",
    `    <titles><title>${escapeXml(title)}</title></titles>`,
    `    <verseOrder>${song.order.map((part) => names[part]).join(" ")}</verseOrder>`,
    "  </properties>",
    "  <lyrics>",
    ...verses,
    "  </lyrics>",
    "</song>",
    "",
  ].join("\n");
}

/** The slides alone, a blank line between them. Without the names of the
 * parts: a program that does not know `[Coro]` would project it. */
export function plainSlides(song: ProjectionSong): string {
  return `${song.parts.flatMap((part) => part.slides.map((slide) => slide.join("\n"))).join("\n\n")}\n`;
}
