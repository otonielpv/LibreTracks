import { describe, expect, it } from "vitest";

import { lyricsOfMarkers, lyricSimilarity, matchSlidesByLyrics, projectionText } from "./projection";

const VERSE = "Santo es el Señor\nDios de los ejércitos\nllena está la tierra";
const CHORUS = "Gloria en las alturas\ngloria a nuestro Rey";
const BRIDGE = "Abre los cielos, desciende\nvenimos a adorar";
const slide = (index: number, text: string, title = false) => ({ index, text, title });
const sing = (...lyrics: string[]) => lyrics.map((text, i) => ({ markerId: `m${i}`, lyrics: text }));

describe("lyrics of the markers", () => {
  it("takes the words only, and repeats sing their original", () => {
    const chart = {
      text: "{section: Intro}\n[G] [D]\n{section: Coro}\n{c: Suave}\n[G]Gloria en las al[D]turas\ngloria a nuestro Rey\n",
      links: [
        { markerId: "i", section: 0 },
        { markerId: "c", section: 1 },
      ],
    };
    const sung = lyricsOfMarkers(chart, ["i", "c", "c~2", "x"]);
    expect([...sung.entries()]).toEqual([
      ["c", CHORUS],
      ["c~2", CHORUS],
    ]);
    expect(lyricsOfMarkers(null, ["c"]).size).toBe(0);
  });
});

describe("slides by what they say", () => {
  it("finds sections in slides without groups, over several slides", () => {
    const slides = [
      slide(0, "Santo", true),
      slide(1, "SANTO ES EL SENOR\nDIOS DE LOS EJERCITOS"),
      slide(2, "Llena está la tierra."),
      slide(3, CHORUS),
      slide(4, BRIDGE),
    ];
    expect([...matchSlidesByLyrics(sing(VERSE, CHORUS, BRIDGE, CHORUS), slides).values()]).toEqual([[1, 2], [3], [4], [3]]);
  });

  it("follows the song's order when a text is written out each time", () => {
    const slides = [slide(1, CHORUS), slide(2, VERSE), slide(3, CHORUS), slide(4, BRIDGE), slide(5, CHORUS)];
    expect([...matchSlidesByLyrics(sing(CHORUS, VERSE, CHORUS, BRIDGE, CHORUS, CHORUS), slides).values()]).toEqual([
      [1],
      [2],
      [3],
      [4],
      [5],
      [1],
    ]);
  });

  it("puts up with small differences, not with another lyric", () => {
    const slides = [slide(1, "Gloria en la altura\ngloria a nuestro gran Rey")];
    expect(matchSlidesByLyrics(sing(CHORUS), slides).get("m0")).toEqual([1]);
    expect(matchSlidesByLyrics(sing(BRIDGE), slides).size).toBe(0);
    expect(matchSlidesByLyrics(sing("", "♪"), slides).size).toBe(0);
    expect(matchSlidesByLyrics(sing(CHORUS), []).size).toBe(0);
  });

  it("does not give a section a slide that holds much more than it", () => {
    expect(matchSlidesByLyrics(sing(CHORUS), [slide(1, `${VERSE}\n${CHORUS}\n${BRIDGE}`)]).size).toBe(0);
  });

  it("compares in other alphabets", () => {
    expect(lyricSimilarity("Святий Господь", "святий, господь!")).toBe(1);
    expect(lyricSimilarity("거룩하신 주님", "거룩하신 주님")).toBe(1);
    expect(lyricSimilarity("", "a")).toBe(0);
  });
});

describe("lyrics to make a presentation", () => {
  const marker = (id: string, name: string, startSeconds: number) => ({ id, name, startSeconds, kind: "custom" as const });
  const chart = {
    text: "{section: V}\n[G]uno\ndos\ntres\n{section: C}\n[C]Gloria\n{section: I}\n[D]\n",
    links: [
      { markerId: "i", section: 2 },
      { markerId: "v", section: 0 },
      { markerId: "c1", section: 1 },
      { markerId: "c2", section: 1 },
    ],
  };
  const markers = [marker("c2", "Coro", 30), marker("i", "Intro", 0), marker("v", "Verso 1", 10), marker("c1", "Coro (x2)", 20), marker("c1~1", "Coro", 40)];

  it("writes each part once, named after its marker, in short slides", () => {
    expect(projectionText(chart, markers)).toEqual({
      text: "[Verso 1]\nuno\ndos\n\ntres\n\n[Coro]\nGloria\n",
      sections: 2,
      slides: 3,
    });
    expect(projectionText(chart, markers, 4)?.slides).toBe(2);
  });

  it("without markers uses the sheet; without words there is nothing", () => {
    expect(projectionText(chart, [])?.text).toBe("[V]\nuno\ndos\n\ntres\n\n[C]\nGloria\n");
    expect(projectionText({ text: "{section: Intro}\n[G] [D]\n", links: [] }, [])).toBeNull();
    expect(projectionText(null, markers)).toBeNull();
  });
});
