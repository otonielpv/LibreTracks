import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { takeBackendDiagnostics } = vi.hoisted(() => ({ takeBackendDiagnostics: vi.fn() }));
vi.mock("@libretracks/shared/desktopApi", () => ({
  isTauriApp: true,
  setCommandObserver: vi.fn(),
  takeBackendDiagnostics,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockRejectedValue(new Error("no")) }));

import {
  describeBackendDiagnostic,
  flushOperations,
  observeCommand,
  pendingOperationsForTest as pending,
  recordFlowFailure,
  recordJsException,
  resetOperationTelemetryForTest,
  startOperationTracking,
} from "./operationTelemetry";
import {
  PENDING_OPERATIONS_KEY,
  resetTelemetrySessionForTest,
  submitAppSession,
  useTelemetryStore,
} from "./telemetry";

const sent = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls
    .filter(([url]) => String(url).endsWith("/operations"))
    .map(([, init]) => JSON.parse(String((init as RequestInit).body)));

describe("operation telemetry", () => {
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    localStorage.clear();
    resetTelemetrySessionForTest();
    resetOperationTelemetryForTest();
    useTelemetryStore.setState({ preference: "enabled" });
    takeBackendDiagnostics.mockReset().mockResolvedValue([]);
    fetchMock = vi.fn().mockResolvedValue(new Response("{}", { status: 202 }));
    vi.stubGlobal("fetch", fetchMock);
  });
  afterEach(() => {
    resetOperationTelemetryForTest();
    vi.unstubAllGlobals();
  });

  it("records nothing without consent", async () => {
    for (const preference of ["undecided", "disabled"] as const) {
      useTelemetryStore.setState({ preference });
      observeCommand("save_project", undefined, { ok: false, error: "x" });
      recordJsException(new Error("x"));
      await recordFlowFailure("ui", new Error("x"));
    }
    expect(pending()).toEqual([]);
    await flushOperations();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("adds equal failures up and never keeps the message or the path", () => {
    const args = { files: [{ fileName: "Él.wav", sourcePath: "C:\\Users\\José\\Él.wav" }] };
    const error = "project error: io error: no se pudo abrir C:\\Users\\José\\Él.wav (os error 2)";
    for (let i = 0; i < 3; i += 1) {
      observeCommand("import_audio_files_from_paths", args, { ok: false, error });
    }
    expect(pending()).toHaveLength(1);
    expect(pending()[0]).toMatchObject({
      operation: "audio_import",
      command: "import_audio_files_from_paths",
      outcome: "error",
      code: "file_not_found",
      osCode: 2,
      traits: ["non_ascii", "non_ascii_home"],
      extension: "wav",
      count: 3,
    });
    expect(JSON.stringify(pending())).not.toMatch(/Jos|Él/);
  });

  it("counts successes with their traits, skipping polling and jobs that only began", () => {
    observeCommand("import_audio_files_from_paths", { files: [{ sourcePath: "/a/ñ.wav" }] }, { ok: true, result: { assets: [], skipped: [] } });
    observeCommand("get_transport_snapshot", undefined, { ok: true, result: {} });
    observeCommand("start_open_project_from_path", { songFile: "/a/b" }, { ok: true, result: true }, false);
    expect(pending()).toHaveLength(1);
    expect(pending()[0]).toMatchObject({ outcome: "success", traits: ["non_ascii"], command: "" });

    observeCommand("start_open_project_from_path", { songFile: "/a/b" }, { ok: true, result: true });
    observeCommand("start_open_project_from_dialog", undefined, { ok: true, result: false }, false);
    observeCommand("analyze_song", {}, { ok: true, result: { cancelled: true } });
    expect(pending().slice(1).map((row) => [row.operation, row.outcome])).toEqual([
      ["project_open", "success"],
      ["project_open", "cancelled"],
      ["song_analysis", "cancelled"],
    ]);
  });

  it("records each file an import left out", () => {
    observeCommand("import_audio_files_from_paths", {}, {
      ok: true,
      result: { assets: [], skipped: [{ fileName: "canción.ogg", reason: "unsupported audio format" }] },
    });
    expect(pending()[0]).toMatchObject({
      outcome: "degraded", code: "unsupported_format", extension: "ogg", traits: ["non_ascii"],
    });
  });

  it("does not count again the failure of a command when the UI catches it", async () => {
    observeCommand("save_project", undefined, { ok: false, error: "no song is loaded" });
    await recordFlowFailure("ui", new Error("no song is loaded"));
    recordJsException("no song is loaded");
    expect(pending()).toHaveLength(1);
    await recordFlowFailure("song_analysis", new TypeError("a.b is undefined"));
    expect(pending()[1]).toMatchObject({ operation: "song_analysis", source: "flow", code: "js_type_error" });
  });

  it("names what the backend wrote on its own", async () => {
    takeBackendDiagnostics.mockResolvedValue([
      { message: "audio source failed to load (its track plays silence): /home/José/Él.wav — decode error", site: "engine.rs:4945" },
      { message: "PANIC at src/x.rs:1:1: index out of bounds", site: "x.rs:1" },
      { message: "project load/save failed: x", site: "project.rs:814" },
    ]);
    await recordFlowFailure("ui", new Error("something else entirely"));
    const [source, panic, ...rest] = pending();
    expect(source).toMatchObject({
      operation: "playback", outcome: "degraded", source: "backend", code: "decode_failed", site: "engine.rs:4945",
      traits: ["non_ascii", "non_ascii_home"], extension: "wav",
    });
    expect(panic).toMatchObject({ operation: "app", outcome: "error", code: "rust_panic", site: "x.rs:1" });
    expect(rest).toHaveLength(1);
    expect(describeBackendDiagnostic({ message: "[audio-driver] asio \"X\" desbloqueado por el usuario", site: "" })).toBeNull();
  });

  it("reads the reason of what the engine survived in silence", () => {
    const read = (message: string) => {
      const details = describeBackendDiagnostic({ message, site: "pad_renderer.cpp:120" });
      return [details?.operation, details?.outcome, details?.failure?.code];
    };
    const folder = "C:\\Users\\José\\AppData\\Local\\pads/warm";
    expect(read(`pad failed to load: ${folder}/C.wav: no such file`)).toEqual(["pads", "degraded", "file_not_found"]);
    expect(read(`pad failed to load: ${folder}/C.wav: sndfile: Format not recognised.`)).toEqual(["pads", "degraded", "unsupported_format"]);
    expect(read("voice guide has no recordings: /v/es/counts/1.wav: no such file")).toEqual(["voice_guide", "degraded", "file_not_found"]);
    expect(read("audio cache could not be opened (its track plays silence): /c/1.wav: System error.")).toEqual(["playback", "degraded", "io_error"]);
    expect(read("audio cache could not be read (its track plays silence): /c/1.wav: read error")).toEqual(["playback", "degraded", "io_error"]);
    expect(read("audio device lost, the transport runs in silence: output device stopped delivering audio callbacks (system suspend or endpoint power-down?)")).toEqual(["audio_device", "degraded", "device_error"]);
    expect(read("audio devices could not be listed: no audio backends")).toEqual(["audio_device", "degraded", "device_error"]);
    expect(
      describeBackendDiagnostic({ message: `pad failed to load: ${folder}/C.wav: no such file`, site: "" })?.paths,
    ).toEqual([`${folder}/C.wav`]);
  });

  it("sends a batch with the version and keeps it when there is no network", async () => {
    await submitAppSession("1.21.0");
    observeCommand("save_project", undefined, { ok: false, error: "x" });
    fetchMock.mockRejectedValueOnce(new Error("offline"));
    await flushOperations();
    expect(pending()).toEqual([]);
    expect(localStorage.getItem(PENDING_OPERATIONS_KEY)).toContain("project_save");

    await flushOperations();
    const [, body] = sent(fetchMock);
    expect(body).toMatchObject({ consentVersion: 4, version: "1.21.0" });
    expect(body.operations).toHaveLength(1);
    expect(localStorage.getItem(PENDING_OPERATIONS_KEY)).toBeNull();
  });

  it("splits long queues and forgets everything when consent is withdrawn", async () => {
    await submitAppSession("1.21.0");
    for (let i = 0; i < 70; i += 1) {
      observeCommand(`made_up_${"a".repeat(i + 1)}`, undefined, { ok: false, error: "x" });
    }
    await flushOperations();
    expect(sent(fetchMock).map((body) => body.operations.length)).toEqual([30, 30, 10]);

    observeCommand("save_project", undefined, { ok: false, error: "x" });
    fetchMock.mockRejectedValue(new Error("offline"));
    await flushOperations();
    useTelemetryStore.getState().setPreference("disabled");
    expect(localStorage.getItem(PENDING_OPERATIONS_KEY)).toBeNull();
  });

  it("throws away what happened before consent was given in this run", async () => {
    await submitAppSession("1.21.0");
    takeBackendDiagnostics
      .mockResolvedValueOnce([{ message: "PANIC at x", site: "x.rs:1" }])
      .mockResolvedValue([]);
    const stop = startOperationTracking({ getSessionPath: () => null, fresh: true });
    await vi.waitFor(() => expect(takeBackendDiagnostics.mock.calls.length).toBeGreaterThan(1));
    await flushOperations();
    expect(sent(fetchMock)).toEqual([]);
    stop();
  });

  it("uses the folder of the open session when a command names no path", async () => {
    const stop = startOperationTracking({ getSessionPath: () => "C:\\Users\\José\\s.ltsession", fresh: false });
    observeCommand("save_project", undefined, { ok: false, error: "x" });
    expect(pending()[0]).toMatchObject({ traits: ["non_ascii", "non_ascii_home"], extension: "" });
    await flushOperations();
    stop();
  });
});
