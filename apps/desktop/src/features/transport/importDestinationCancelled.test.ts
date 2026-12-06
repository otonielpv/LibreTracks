import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import {
  IMPORT_DESTINATION_CANCELLED_TAG,
  isImportDestinationCancelled,
} from "./importDestinationCancelled";

describe("isImportDestinationCancelled", () => {
  it("recognises the tag as an Error or a raw invoke string", () => {
    expect(isImportDestinationCancelled(new Error(IMPORT_DESTINATION_CANCELLED_TAG))).toBe(true);
    expect(isImportDestinationCancelled(IMPORT_DESTINATION_CANCELLED_TAG)).toBe(true);
  });

  it("leaves real import failures alone", () => {
    expect(isImportDestinationCancelled(new Error("invalid Zip archive"))).toBe(false);
    expect(isImportDestinationCancelled(null)).toBe(false);
  });

  it("matches the tag the backend actually returns", () => {
    const source = readFileSync(
      resolve(__dirname, "../../../src-tauri/src/commands/project.rs"),
      "utf8",
    );
    expect(source).toContain(
      `const IMPORT_DESTINATION_CANCELLED_TAG: &str = "${IMPORT_DESTINATION_CANCELLED_TAG}";`,
    );
  });
});
