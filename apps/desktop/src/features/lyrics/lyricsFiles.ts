import { proPresenterFile } from "@libretracks/shared/charts/proPresenterFile";
import { openLyricsXml, plainSlides } from "@libretracks/shared/charts/projectionFile";
import type { ProjectionSong } from "@libretracks/shared/charts/projection";
import type { LyricsSoftware } from "@libretracks/shared/models";

import { canCreatePresentations, type LyricsFile, type RegionReport } from "./lyricsApi";

/** Programs that take the song as a file, because their API cannot make it. */
export function importsFiles(software: LyricsSoftware | null): software is LyricsSoftware {
  return software !== null && !canCreatePresentations(software);
}

/**
 * The song's name, or another one when the program already has it: on a repeated
 * name Holyrics offers to replace the song. Same ending as FreeShow's copies.
 */
export function fileSongName(report: RegionReport): string {
  const same = (name: string | undefined) => name?.trim().toLowerCase() === report.regionName.trim().toLowerCase();
  const taken = same(report.link?.presentationName) || report.suggestions.some(({ name }) => same(name));
  return taken ? `${report.regionName} (LibreTracks)` : report.regionName;
}

/** A song's lyrics as the file that program imports. */
export function lyricsFile(software: LyricsSoftware, name: string, song: ProjectionSong): LyricsFile {
  if (software === "openLp") return { name, extension: "xml", text: openLyricsXml(name, song) };
  if (software === "proPresenter") return { name, extension: "pro", bytes: [...proPresenterFile(name, song)] };
  return plainLyricsFile(name, song);
}

/** Only the slides: what every program can import. */
export function plainLyricsFile(name: string, song: ProjectionSong): LyricsFile {
  return { name, extension: "txt", text: plainSlides(song) };
}

/** What to do after saving, for the programs that need one more step: OpenLP
 * only tells its service's songs, not the library's. */
export function afterImportKey(software: LyricsSoftware | null): string | null {
  return software === "openLp" ? "lyrics.fromSong.addToService" : null;
}
