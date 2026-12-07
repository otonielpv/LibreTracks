import { describe, expect, it } from "vitest";
import type { SectionMarkerSummary, SongView } from "@libretracks/shared/models";

import { localizedMarkerName, localizeSongMarkers } from "./markerNameLocale";

const marker = (name: string, kind?: SectionMarkerSummary["kind"]): SectionMarkerSummary => ({
  id: name,
  name,
  startSeconds: 0,
  kind,
});

describe("localizedMarkerName", () => {
  it("shows a standard name in the current language, keeping its number", () => {
    expect(localizedMarkerName(marker("Coro 2", "chorus"), "pt-BR")).toBe("Refrão 2");
    expect(localizedMarkerName(marker("Refrão", "chorus"), "en")).toBe("Chorus");
    expect(localizedMarkerName(marker("chorus 3", "chorus"), "es")).toMatch(/ 3$/);
    expect(localizedMarkerName(marker("Verse 1", "verse"), "pt-BR")).toBe("Verso 1");
  });

  it("leaves names the user typed alone", () => {
    expect(localizedMarkerName(marker("Coro final", "chorus"), "pt-BR")).toBe("Coro final");
    expect(localizedMarkerName(marker("Puente", "chorus"), "pt-BR")).toBe("Puente");
    expect(localizedMarkerName(marker("Coro", "custom"), "pt-BR")).toBe("Coro");
    expect(localizedMarkerName(marker("Coro"), "pt-BR")).toBe("Coro");
  });
});

describe("localizeSongMarkers", () => {
  const song = { sectionMarkers: [marker("Coro 1", "chorus"), marker("Mi parte", "custom")] } as SongView;

  it("returns the same song when nothing changes", () => {
    const english = localizeSongMarkers(song, "en")!;
    expect(english.sectionMarkers.map((m) => m.name)).toEqual(["Chorus 1", "Mi parte"]);
    expect(localizeSongMarkers(english, "en")).toBe(english);
    expect(localizeSongMarkers(song, "xx")).toBe(song);
  });
});
