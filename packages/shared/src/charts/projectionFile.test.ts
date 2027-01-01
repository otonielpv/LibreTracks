import { describe, expect, it } from "vitest";

import { projectionSong, type ProjectionSong } from "./projection";
import { openLyricsXml, plainSlides } from "./projectionFile";

const marker = (id: string, name: string, startSeconds: number) => ({ id, name, startSeconds, kind: "custom" as const });
const chart = {
  text: "{section: V}\n[G]Señor & <Rey>\ndos\ntres\n{section: C}\n[C]Canción\n",
  links: [
    { markerId: "v", section: 0 },
    { markerId: "c", section: 1 },
  ],
};
const song = projectionSong(chart, [marker("v", "Verso 1", 0), marker("c", "Coro", 10), marker("c~1", "Coro", 20)])!;

/** The verse name each part of `names` gets. */
function versesOf(...names: string[]): string[] {
  const parts = names.map((name, index) => ({ name, slides: [[`letra ${index}`]] }));
  const made: ProjectionSong = { parts, order: parts.map((_, index) => index) };
  return [...openLyricsXml("x", made).matchAll(/<verse name="(.*?)">/g)].map((match) => match[1]);
}

describe("lyrics as a file to import", () => {
  it("writes OpenLyrics: the parts once, the order with its repeats, a <lines> per slide", () => {
    expect(openLyricsXml('Día "1"', song)).toBe(
      [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<song xmlns="http://openlyrics.info/namespace/2009/song" version="0.8">',
        "  <properties>",
        "    <titles><title>Día &quot;1&quot;</title></titles>",
        "    <verseOrder>v1 c1 c1</verseOrder>",
        "  </properties>",
        "  <lyrics>",
        '    <verse name="v1">',
        '      <lines break="optional">Señor &amp; &lt;Rey&gt;<br/>dos</lines>',
        "      <lines>tres</lines>",
        "    </verse>",
        '    <verse name="c1">',
        "      <lines>Canción</lines>",
        "    </verse>",
        "  </lyrics>",
        "</song>",
        "",
      ].join("\n"),
    );
  });

  it("is well-formed XML whatever the lyrics hold", () => {
    const odd: ProjectionSong = { parts: [{ name: "", slides: [["a\u0000\u000b]]> 🙏 &amp;"]] }], order: [0] };
    const xml = openLyricsXml("x", odd);
    expect(xml).toContain("<lines>a]]&gt; 🙏 &amp;amp;</lines>");
  });

  it("never names two parts the same, and keeps the numbers that were written", () => {
    expect(versesOf("Verso", "Verso 1", "Verso 2", "Verso 2", "Verso")).toEqual(["v3", "v1", "v2", "v4", "v5"]);
    expect(versesOf("Pre-Coro", "Coro", "Coro final", "Puente", "Intro", "Outro", "Tag", "Lo que sea")).toEqual([
      "p1", "c1", "c2", "b1", "i1", "e1", "o1", "o2",
    ]);
  });

  it("writes plain slides without the names of the parts", () => {
    expect(plainSlides(song)).toBe("Señor & <Rey>\ndos\n\ntres\n\nCanción\n");
  });
});
