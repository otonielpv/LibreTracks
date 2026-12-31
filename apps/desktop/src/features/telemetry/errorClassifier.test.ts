import { describe, expect, it } from "vitest";

import {
  classifyError,
  classifyMessage,
  collectPaths,
  errorHint,
  errorSite,
  errorText,
  pathExtension,
  pathTraits,
} from "./errorClassifier";
import { HINT_WORDS } from "./operationTaxonomy";

describe("error codes", () => {
  // Real wording of the backend and of the systems it runs on.
  it.each([
    ["project error: song is invalid: clip abc spans the boundary between region r1 and the next region", "no_room"],
    ["song is invalid: clip abc at 3.5s falls outside every region", "no_room"],
    ["project error: unsupported audio format for file: C:\\Users\\José\\canción.ogg", "unsupported_format"],
    ["project error: insufficient disk space: needs 100 bytes, 3 available", "disk_full"],
    ["not enough space: 100 bytes needed, 3 free", "quota_exceeded"],
    ["project error: audio decode error: malformed stream", "decode_failed"],
    ["project error: json error: expected value at line 1 column 1", "data_corrupt"],
    ["project error: unsupported song format version: 9", "unsupported_version"],
    ["song is invalid: duplicate clip id: x", "validation_failed"],
    ["clip not found: x", "entity_not_found"],
    ["no song is loaded", "no_song_loaded"],
    ["reference read only: delete_clip", "read_only"],
    ["transport state is unavailable", "state_busy"],
    ["the account is not connected", "not_connected"],
    ["google drive returned HTTP 500: {}", "http_error"],
    ["network error: error sending request for url (https://x.y/z)", "network"],
    ["no se puede conectar: connection refused", "network"],
    ["could not switch to 48000 Hz for this session: nope", "sample_rate"],
    ["[audio-driver] asio \"Focusrite USB\" falló al sondearlo", "device_error"],
    ["algo que nadie ha previsto", "unknown"],
  ])("%s -> %s", (message, code) => {
    expect(classifyMessage(message, "linux").code).toBe(code);
  });

  it("trusts the system number over a text Windows translates", () => {
    const message = "io error: El sistema no puede encontrar la ruta especificada. (os error 3)";
    expect(classifyMessage(message, "windows")).toMatchObject({ code: "file_not_found", osCode: 3 });
    expect(classifyMessage("io error: x (os error 28)", "linux").code).toBe("disk_full");
    expect(classifyMessage("io error: x (os error 112)", "windows").code).toBe("disk_full");
    expect(classifyMessage("io error: x (os error 63)", "apple").code).toBe("path_too_long");
    expect(classifyMessage("io error: x (os error 9999)", "windows").code).toBe("io_error");
  });

  it("does not let a file name decide the code", () => {
    expect(classifyMessage("audio decode error: /home/ana/Network Timeout.wav", "linux").code).toBe("decode_failed");
  });

  it("tells a cancellation from an error", () => {
    expect(classifyMessage("the transfer was cancelled", "linux").cancelled).toBe(true);
    expect(classifyError(Object.assign(new Error("x"), { name: "AbortError" })).cancelled).toBe(true);
    expect(classifyMessage("Cancelled.wav was not found").cancelled).toBe(false);
  });

  it("reads exceptions and the typed errors of our crates", () => {
    expect(classifyError(new TypeError("x is undefined")).code).toBe("js_type_error");
    expect(classifyError(new TypeError("Failed to fetch")).code).toBe("network");
    expect(classifyError(new Error("no song is loaded")).code).toBe("no_song_loaded");
    expect(errorText({ kind: "notConnected" })).toBe("not Connected");
    expect(classifyError({ kind: "notConnected" }).code).toBe("not_connected");
    expect(classifyError(undefined).code).toBe("unknown");
  });
});

describe("nothing private leaves in a hint", () => {
  it.each([
    "io error: could not open C:\\Users\\José Pérez\\Música\\Cuán grande es Él.wav (os error 2)",
    "could not open /Users/José/Cuán grande es Él.wav: permission denied",
    "could not open \"Cuán grande es Él\" from 'José'",
    "failed to load Grande.wav",
    "could not read \\\\servidor\\José\\Él.wav",
    "http error at https://drive.example/José?token=secreto",
    "clip 8f3a-grande not found for user José",
  ])("%s", (message) => {
    const words = errorHint(message).split(" ");
    const allowed = new Set<string>(["*", ...HINT_WORDS]);
    expect(words.filter((word) => !allowed.has(word))).toEqual([]);
    expect(words.join(" ")).not.toMatch(/jose|perez|grande|cuan|secreto|servidor|musica/i);
  });

  it("keeps the generic wording that tells what happened", () => {
    expect(errorHint("could not open /Users/José/x.wav: permission denied")).toBe("could not open * permission denied");
    expect(errorHint("José Pérez")).toBe("");
  });

  it("points at our own bundle, never at a path", () => {
    const error = new Error("x");
    error.stack = "TypeError: x\n    at Ze (http://tauri.localhost/assets/index-Ab12.js:10:345)\n";
    expect(errorSite(error)).toBe("index-Ab12.js:10:345");
    expect(errorSite("text")).toBe("");
  });
});

describe("path traits", () => {
  it("sees accents, wherever they are and however they are written", () => {
    expect(pathTraits(["C:\\Users\\José\\a.wav"])).toEqual(["non_ascii", "non_ascii_home"]);
    expect(pathTraits(["C:\\Users\\ana\\canción.wav"])).toEqual(["non_ascii"]);
    expect(pathTraits(["/Users/ana/canción.wav".normalize("NFD")])).toEqual(["decomposed", "non_ascii"]);
    expect(pathTraits(["C:\\Users\\ana\\a.wav"])).toEqual(["plain"]);
    expect(pathTraits([])).toEqual([]);
  });

  it("sees the other usual suspects", () => {
    expect(pathTraits(["\\\\nas\\audio\\a.wav"])).toEqual(["network_share"]);
    expect(pathTraits(["\\\\?\\C:\\audio\\a.wav"])).toEqual(["plain"]);
    expect(pathTraits(["/Volumes/USB/#1 a.wav"])).toEqual(["external_drive", "spaces", "special_chars"]);
    expect(pathTraits(["D:\\OneDrive\\a.wav"])).toEqual(["external_drive", "synced_folder"]);
    expect(pathTraits([`/home/ana/${"x".repeat(260)}.wav`])).toEqual(["long_path"]);
    expect(pathTraits(["C:\\audio.\\a.wav"])).toEqual(["trailing_dot_space"]);
    expect(pathTraits(["content://com.android/doc/1"])).toEqual(["content_uri"]);
  });

  it("finds the paths in the arguments and ignores the bytes", () => {
    expect(
      collectPaths({
        files: [{ fileName: "a.wav", sourcePath: "/x/a.wav" }, { fileName: "b", bytes: [1, 2, 3] }],
        name: "/not/a/path/key",
        writePath: "C:\\out.ltset",
      }),
    ).toEqual(["/x/a.wav", "C:\\out.ltset"]);
    expect(pathExtension(["/x/a.WAV"])).toBe("wav");
    expect(pathExtension(["/x/a.secreto"])).toBe("other");
    expect(pathExtension(["/x/a"])).toBe("");
  });
});
