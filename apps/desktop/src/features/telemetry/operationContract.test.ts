import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

import * as server from "../../../../website/functions/api/telemetry/_operations";
import { operationLabels } from "../../../../website/src/components/analytics/operationLabels";
import { BACKEND_MESSAGES } from "./operationTelemetry";
import * as app from "./operationTaxonomy";

const repository = resolve(process.cwd(), "../..");
const lists = [
  "OPERATIONS", "OUTCOMES", "SOURCES", "ERROR_CODES", "PATH_TRAITS", "EXTENSIONS", "HINT_WORDS",
] as const;

describe("operation telemetry contract", () => {
  it.each(lists)("%s is the same in the app and in the API", (name) => {
    expect([...server[name]].sort()).toEqual([...app[name]].sort());
  });

  it("has wording in both languages for everything the dashboard shows", () => {
    for (const language of ["es", "en"]) {
      const labels = operationLabels[language];
      const keys = [
        ...app.OPERATIONS, ...app.ERROR_CODES, ...app.PATH_TRAITS,
        ...app.SOURCES.map((source) => `source_${source}`),
        ...server.CATEGORIES.map((category) => `category_${category}`),
      ];
      expect(keys.filter((key) => !labels[key]), language).toEqual([]);
    }
  });

  it("still finds in Rust or C++ the lines it recognises", () => {
    const read = (folder: string, pattern: string) =>
      execFileSync("git", ["ls-files", pattern], { cwd: resolve(repository, folder), encoding: "utf8" })
        .trim()
        .split("\n")
        .map((file) => readFileSync(resolve(repository, folder, file), "utf8"))
        .join("\n");
    const engine =
      read("native/audio-engine-v2/src", "*.cpp") + read("native/audio-engine-v2/src", "*.mm");
    const backend = read("apps/desktop/src-tauri/src", "*.rs") + engine;
    expect(BACKEND_MESSAGES.map(([text]) => text).filter((text) => !backend.includes(text))).toEqual([]);

    // And the other way round: what the engine reports has an operation.
    const reported = [...engine.matchAll(/report_problem\((?:std::string\()?\s*"([^"]+)"/g)].map(
      (match) => match[1],
    );
    expect(reported.length).toBeGreaterThan(10);
    expect(
      reported.filter((text) => !BACKEND_MESSAGES.some(([known]) => text.startsWith(known))),
    ).toEqual([]);
  });

  it("gives every command of the app an operation", () => {
    const table = JSON.parse(
      readFileSync(resolve(repository, "scripts/link-commands.json"), "utf8"),
    ) as Record<string, unknown>;
    const commands = [
      ...(table.referenceAllowed as string[]),
      ...(table.referenceBlocked as string[]),
    ];
    expect(commands.length).toBeGreaterThan(300);
    expect(commands.filter((command) => app.operationForCommand(command) === "other").sort()).toEqual([]);
  });

  it("puts the main commands where one would look for them", () => {
    const expected: Record<string, app.Operation> = {
      save_project: "project_save",
      start_save_project_as: "project_save",
      start_open_project_from_path: "project_open",
      start_create_song_named_at: "project_create",
      start_import_session_package_from_dialog: "session_import",
      start_import_song_package_from_path: "song_add",
      start_pick_and_import_song_from_dialog: "song_add",
      pick_and_import_external_project_from_dialog: "external_project_import",
      import_audio_files_from_paths: "audio_import",
      start_import_library_assets_from_dialog: "audio_import",
      export_session_package: "session_export",
      export_region_as_package: "song_export",
      analyze_song: "song_analysis",
      measure_song_loudness: "level_songs",
      render_song_audio: "audio_render",
      create_medley: "medley",
      cloud_upload: "cloud",
      create_clips_with_auto_tracks: "clip_edit",
      update_audio_settings: "audio_device",
      link_join: "network_session",
      import_video_files: "video",
    };
    for (const [command, operation] of Object.entries(expected)) {
      expect(app.operationForCommand(command), command).toBe(operation);
    }
  });
});
