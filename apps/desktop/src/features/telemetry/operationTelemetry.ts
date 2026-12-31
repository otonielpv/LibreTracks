import {
  isTauriApp,
  setCommandObserver,
  takeBackendDiagnostics,
  type BackendDiagnostic,
  type CommandOutcome,
} from "@libretracks/shared/desktopApi";

import {
  classifyError,
  classifyMessage,
  collectPaths,
  errorSite,
  errorText,
  pathExtension,
  pathTraits,
  type Classification,
} from "./errorClassifier";
import {
  countsAsSuccess,
  operationForCommand,
  type Operation,
  type Outcome,
  type Source,
} from "./operationTaxonomy";
import {
  PENDING_OPERATIONS_KEY,
  postTelemetry,
  telemetryVersion,
  useTelemetryStore,
} from "./telemetry";

/**
 * Reliability statistics: how each operation ends and, when it fails, a
 * classified reason (docs/TELEMETRY.md, "Operation outcomes").
 *
 * Four places feed it:
 * - `command`: every Tauri command, observed once in `invokeCommand`.
 * - `backend`: what Rust writes to errors.log without failing a command
 *   (background jobs, tracks that play silence, panics, the last crash).
 * - `flow`: failures of the UI's own logic, caught in `runAction` and others.
 * - `js`: uncaught exceptions and render crashes.
 *
 * Equal results are added up in memory and sent in batches, so a command that
 * fails thirty times a second is one row with a count.
 */

export type OperationRow = {
  operation: Operation;
  /** Name of the command, only on failures. */
  command: string;
  source: Source;
  outcome: Outcome;
  code: string;
  osCode: number | null;
  /** Generic words of a closed vocabulary; everything else is `*`. */
  hint: string;
  /** Position in LibreTracks' own code. */
  site: string;
  traits: string[];
  extension: string;
  count: number;
};

const FIRST_ERROR_FLUSH_MS = 5_000;
const FLUSH_INTERVAL_MS = 60_000;
const IDLE_FLUSH_INTERVAL_MS = 5 * 60_000;
const MAX_ROWS_PER_REQUEST = 30;
const MAX_PENDING_ROWS = 200;
const SAME_FAILURE_WINDOW_MS = 60_000;

const pending = new Map<string, OperationRow>();
/** Failures already recorded, to skip the same one when it reaches the UI. */
const recentFailures = new Map<string, number>();
let flushing: Promise<void> | null = null;
let earlyFlush: number | undefined;
let lastFlushAt = 0;
let sessionPath: () => string | null | undefined = () => null;

const enabled = () => useTelemetryStore.getState().preference === "enabled";

function rowKey(row: OperationRow): string {
  return JSON.stringify([
    row.operation, row.command, row.source, row.outcome, row.code, row.osCode,
    row.hint, row.site, row.traits, row.extension,
  ]);
}

function add(row: OperationRow): void {
  const key = rowKey(row);
  const existing = pending.get(key);
  if (existing) {
    existing.count = Math.min(10_000, existing.count + row.count);
  } else if (pending.size < MAX_PENDING_ROWS) {
    pending.set(key, { ...row });
  }
}

/** Statistics never break what they observe. */
function quietly(work: () => void): void {
  try {
    work();
  } catch {
    // Nothing to do, and nobody to tell.
  }
}

type Details = {
  operation: Operation;
  source: Source;
  outcome: Outcome;
  command?: string;
  site?: string;
  paths?: string[];
  failure?: Classification;
};

function record({ operation, source, outcome, command, site, paths = [], failure }: Details): void {
  if (!enabled()) return;
  // Without a path of its own, the folder of the open session is the one the
  // operation works in (saving, preparing audio...).
  const session = sessionPath();
  const relevant = paths.length > 0 ? paths : session ? [session] : [];
  add({
    operation,
    source,
    outcome,
    command: command ?? "",
    code: failure?.code ?? "",
    osCode: failure?.osCode ?? null,
    hint: failure?.hint ?? "",
    site: site ?? "",
    traits: pathTraits(relevant),
    extension: pathExtension(paths),
    count: 1,
  });
  if (outcome === "error" || outcome === "degraded") scheduleEarlyFlush();
}

const failureKey = (message: string) => message.trim().slice(0, 300);

function rememberFailure(message: string): void {
  const now = Date.now();
  for (const [key, at] of recentFailures) {
    if (now - at > SAME_FAILURE_WINDOW_MS) recentFailures.delete(key);
  }
  if (message) recentFailures.set(failureKey(message), now);
}

function alreadyRecorded(message: string): boolean {
  if (!message) return false;
  const text = failureKey(message);
  const now = Date.now();
  for (const [key, at] of recentFailures) {
    // Backend lines wrap the message ("session import failed: ..."), and the
    // UI may wrap it again.
    if (now - at <= SAME_FAILURE_WINDOW_MS && (key.includes(text) || text.includes(key))) return true;
  }
  return false;
}

/**
 * A failure caught by the UI. The command or background job behind it has
 * usually been recorded already, with more detail: then this adds nothing.
 */
export async function recordFlowFailure(
  operation: Operation,
  error: unknown,
  paths?: string[],
): Promise<void> {
  try {
    if (!enabled()) return;
    await drainBackendDiagnostics();
    const message = errorText(error);
    if (alreadyRecorded(message)) return;
    const failure = classifyError(error);
    rememberFailure(message);
    record({
      operation,
      source: "flow",
      outcome: failure.cancelled ? "cancelled" : "error",
      paths,
      failure,
      site: errorSite(error),
    });
  } catch {
    // Callers do not wait for this, so a rejection would surface as an error.
  }
}

/** An exception nobody caught, or one that took a screen down. */
export function recordJsException(error: unknown): void {
  quietly(() => jsException(error));
}

function jsException(error: unknown): void {
  const message = errorText(error);
  if (!enabled() || /ResizeObserver loop/.test(message) || alreadyRecorded(message)) return;
  const failure = classifyError(error);
  if (failure.cancelled) return;
  rememberFailure(message);
  record({
    operation: "ui",
    source: "js",
    outcome: "error",
    failure: failure.code === "unknown" ? { ...failure, code: "js_error" } : failure,
    site: errorSite(error),
  });
}

type Skipped = { fileName?: unknown; reason?: unknown };

/** Commands that open a dialog and answer null or false when it is closed. */
const ASKS_THE_USER = /^(start_|pick_and_|export_)/;

/**
 * Registered on `invokeCommand` by the tracker. Also called directly by the
 * few screens that listen for the end of a background job themselves.
 */
export function observeCommand(
  command: string,
  args: Record<string, unknown> | undefined,
  outcome: CommandOutcome,
  finished = true,
): void {
  quietly(() => commandOutcome(command, args, outcome, finished));
}

function commandOutcome(
  command: string,
  args: Record<string, unknown> | undefined,
  outcome: CommandOutcome,
  finished: boolean,
): void {
  if (!enabled() || command === "take_backend_diagnostics" || command === "append_frontend_error") return;
  const operation = operationForCommand(command);
  if (!outcome.ok) {
    const failure = classifyError(outcome.error);
    const message = errorText(outcome.error);
    // This one reports its failure twice: by event and by return value.
    if (command.startsWith("export_session_package") && alreadyRecorded(message)) return;
    rememberFailure(message);
    record({
      operation, command, source: "command", failure,
      outcome: failure.cancelled ? "cancelled" : "error",
      paths: collectPaths(args),
    });
    return;
  }
  const result = outcome.result as { cancelled?: unknown; skipped?: unknown } | null | undefined;
  if (result && typeof result === "object" && Array.isArray(result.skipped)) {
    for (const entry of (result.skipped as Skipped[]).slice(0, 50)) {
      const message = String(entry?.reason ?? "");
      rememberFailure(message);
      record({
        operation, command, source: "command", outcome: "degraded",
        failure: classifyMessage(message),
        paths: typeof entry?.fileName === "string" ? [entry.fileName] : [],
      });
    }
  }
  const cancelled =
    Boolean(result && typeof result === "object" && result.cancelled === true) ||
    (ASKS_THE_USER.test(command) && (outcome.result === null || outcome.result === false));
  if (!cancelled && (!finished || !countsAsSuccess(command))) return;
  record({
    operation, source: "command",
    outcome: cancelled ? "cancelled" : "success",
    paths: collectPaths(args),
  });
}

/**
 * How the lines Rust writes to errors.log map to an operation. The contract
 * test checks that each text still exists in the Rust sources.
 */
export const BACKEND_MESSAGES: Array<[string, Operation, Outcome] | [string, null]> = [
  ["PANIC at", "app", "error"],
  ["[crash]", "app", "error"],
  ["webview renderer gone", "app", "error"],
  ["webview content process terminated", "app", "error"],
  ["[ios-ui]", "ui", "degraded"],
  // Null: the UI hears how these jobs ended and records it with more detail.
  ["project load/save failed", null],
  ["session import failed", null],
  ["session export failed", null],
  ["collect files failed", null],
  ["library import failed", null],
  ["library import skipped", null],
  ["collect files: could not copy", "collect_files", "degraded"],
  ["could not stage picked audio", "audio_import", "degraded"],
  ["selector persistible", "audio_import", "degraded"],
  ["could not copy project audio", "external_project_import", "degraded"],
  ["audio source failed to load", "playback", "degraded"],
  // From the C++ engine (report_problem), which carries on in silence.
  ["pad failed to load", "pads", "degraded"],
  ["voice guide", "voice_guide", "degraded"],
  ["audio cache could not be", "playback", "degraded"],
  ["audio device could not", "audio_device", "degraded"],
  ["audio devices could not", "audio_device", "degraded"],
  ["audio device lost", "audio_device", "degraded"],
  ["background audio preparation failed", "playback", "degraded"],
  ["could not switch to", "audio_device", "degraded"],
  ["asked for", "audio_device", "degraded"],
  ["[audio-driver]", "audio_device", "degraded"],
  ["speech:", "song_analysis", "degraded"],
  ["remote:", "remote", "degraded"],
  ["mcp:", "mcp", "error"],
];

export function describeBackendDiagnostic({ message, site }: BackendDiagnostic): Details | null {
  // Written when the user unblocks a driver: an action, not a failure.
  if (message.includes("desbloqueado por el usuario")) return null;
  const known = BACKEND_MESSAGES.find(([text]) => message.startsWith(text));
  if (known && known[1] === null) return null;
  const isVideo = /mpv|video/i.test(message.slice(0, 80));
  const failure = classifyMessage(message);
  if (message.startsWith("[crash]")) failure.code = "native_crash";
  else if (message.startsWith("PANIC at")) failure.code = "rust_panic";
  else if (message.startsWith("webview")) failure.code = "webview_crash";
  return {
    operation: known?.[1] ?? (isVideo ? "video" : "other"),
    outcome: failure.cancelled ? "cancelled" : (known?.[2] ?? "degraded"),
    source: "backend",
    failure,
    site,
    // Paths inside the line, read here and reduced to traits.
    paths: message.match(/(?:[A-Za-z]:\\|\\\\|\/)[^:;"()\n]+\.[A-Za-z0-9]{2,9}/g) ?? [],
  };
}

async function drainBackendDiagnostics(): Promise<void> {
  if (!isTauriApp) return;
  let entries: BackendDiagnostic[] = [];
  try {
    entries = (await takeBackendDiagnostics()) ?? [];
  } catch {
    return;
  }
  for (const entry of entries) {
    const details = describeBackendDiagnostic(entry);
    if (!details) continue;
    rememberFailure(entry.message);
    record(details);
  }
}

// ---------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------

type StoredRows = Array<{ version: string; rows: OperationRow[] }>;

function readStored(): StoredRows {
  try {
    const parsed = JSON.parse(localStorage.getItem(PENDING_OPERATIONS_KEY) ?? "[]") as unknown;
    return Array.isArray(parsed)
      ? (parsed as StoredRows).filter(
          (batch) => batch && typeof batch.version === "string" && Array.isArray(batch.rows),
        )
      : [];
  } catch {
    return [];
  }
}

function writeStored(batches: StoredRows): void {
  try {
    if (batches.length) localStorage.setItem(PENDING_OPERATIONS_KEY, JSON.stringify(batches));
    else localStorage.removeItem(PENDING_OPERATIONS_KEY);
  } catch {
    // Storage full: these statistics are the first thing to give up.
  }
}

/**
 * Moves what is in memory to storage. Many sessions run without a network (a
 * church, a stage), and an app closed after a failure must not lose it: what
 * is stored goes out on the next start, under the version that recorded it.
 */
function park(version: string): void {
  if (!enabled() || pending.size === 0) return;
  const batches = readStored();
  const rows = [...pending.values()];
  pending.clear();
  const total = batches.reduce((sum, batch) => sum + batch.rows.length, 0);
  const room = Math.max(0, MAX_PENDING_ROWS - total);
  if (room === 0) return;
  // Failures first when there is no room for everything.
  rows.sort((left, right) => Number(left.outcome === "success") - Number(right.outcome === "success"));
  batches.push({ version, rows: rows.slice(0, room) });
  writeStored(batches);
}

export function flushOperations(): Promise<void> {
  flushing ??= (async () => {
    const version = telemetryVersion();
    if (!version) return;
    await drainBackendDiagnostics();
    lastFlushAt = Date.now();
    park(version);
    for (;;) {
      const [batch] = readStored();
      if (!batch) return;
      const rows = batch.rows.slice(0, MAX_ROWS_PER_REQUEST);
      if (rows.length && !(await postTelemetry("operations", batch.version, { operations: rows }))) return;
      // Consent may have been withdrawn while the request was in flight.
      if (!enabled()) return;
      const [current, ...others] = readStored();
      if (!current) return;
      const left = current.rows.slice(rows.length);
      writeStored(left.length ? [{ version: current.version, rows: left }, ...others] : others);
    }
  })().finally(() => {
    flushing = null;
  });
  return flushing;
}

function scheduleEarlyFlush(): void {
  if (earlyFlush !== undefined || !telemetryVersion()) return;
  const wait = Math.max(FIRST_ERROR_FLUSH_MS, lastFlushAt + FLUSH_INTERVAL_MS - Date.now());
  earlyFlush = window.setTimeout(() => {
    earlyFlush = undefined;
    void flushOperations();
  }, wait);
}

/**
 * Starts the capture. `getSessionPath` gives the file of the open session,
 * which is read on the device to derive traits. `fresh` is true when consent
 * was given in this very run: what Rust gathered before it is thrown away.
 */
export function startOperationTracking(options: {
  getSessionPath: () => string | null | undefined;
  fresh: boolean;
}): () => void {
  let stopped = false;
  sessionPath = options.getSessionPath;
  void (async () => {
    if (options.fresh && isTauriApp) await takeBackendDiagnostics().catch(() => []);
    if (stopped) return;
    setCommandObserver(observeCommand);
    await flushOperations();
  })();
  const interval = window.setInterval(() => void flushOperations(), IDLE_FLUSH_INTERVAL_MS);
  const onHide = () => {
    if (document.visibilityState !== "hidden") return;
    const version = telemetryVersion();
    if (version) park(version);
    void flushOperations();
  };
  const onPageHide = () => {
    const version = telemetryVersion();
    if (version) park(version);
  };
  document.addEventListener("visibilitychange", onHide);
  window.addEventListener("pagehide", onPageHide);
  return () => {
    stopped = true;
    setCommandObserver(null);
    window.clearInterval(interval);
    window.clearTimeout(earlyFlush);
    earlyFlush = undefined;
    document.removeEventListener("visibilitychange", onHide);
    window.removeEventListener("pagehide", onPageHide);
    pending.clear();
    recentFailures.clear();
  };
}

export function pendingOperationsForTest(): OperationRow[] {
  return [...pending.values()];
}

export function resetOperationTelemetryForTest(): void {
  pending.clear();
  recentFailures.clear();
  window.clearTimeout(earlyFlush);
  earlyFlush = undefined;
  lastFlushAt = 0;
  flushing = null;
  sessionPath = () => null;
}
