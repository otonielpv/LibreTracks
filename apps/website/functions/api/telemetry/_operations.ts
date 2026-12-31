/**
 * Closed vocabulary of the operation outcomes, server copy.
 *
 * The app's copy is `apps/desktop/src/features/telemetry/operationTaxonomy.ts`
 * and `operationContract.test.ts` there compares both. A value has to reach
 * this file, deployed, before an app that sends it is released: rows with
 * unknown values are dropped.
 *
 * The leading underscore keeps Pages from turning this file into a route.
 */

export const OPERATIONS = [
  // Project
  "project_create", "project_open", "project_save", "session_import", "session_export",
  "template", "collect_files",
  // Songs
  "song_add", "song_edit", "song_export", "medley", "arrangement", "external_project_import",
  // Audio
  "audio_import", "library", "missing_media", "clip_edit", "track_edit", "timeline_edit",
  "waveform", "audio_render", "eq", "mix",
  // Analysis
  "song_analysis", "level_songs",
  // Content
  "lyrics", "charts", "planning_center", "video", "cues", "cue_community", "pads", "rhythm",
  "automation", "languages", "voice_guide", "metronome",
  // Connections
  "cloud", "network_session", "remote", "redundancy", "mcp", "midi", "audio_device",
  // General
  "playback", "undo_redo", "settings", "app", "ui", "other",
] as const;

export const OUTCOMES = ["success", "error", "cancelled", "degraded"] as const;

export const SOURCES = ["command", "backend", "flow", "js"] as const;

export const ERROR_CODES = [
  "no_room", "unsupported_format", "unsupported_version", "invalid_name", "empty_selection",
  "read_only", "structure_locked", "forbidden", "transport_locked", "no_song_loaded",
  "already_exists", "already_running", "invalid_input", "not_configured",
  "disk_full", "storage_full", "file_too_large", "network", "timeout", "permission_denied",
  "file_in_use", "file_not_found", "path_invalid", "path_too_long", "io_error", "quota_exceeded",
  "not_connected", "device_error", "sample_rate", "port_in_use", "rate_limited", "http_error",
  "out_of_memory", "unsupported_hardware", "component_missing",
  "decode_failed", "data_corrupt", "validation_failed", "entity_not_found", "state_busy",
  "engine_error", "engine_command", "invalid_arguments", "command_missing",
  "rust_panic", "native_crash", "webview_crash",
  "js_type_error", "js_reference_error", "js_range_error", "js_syntax_error", "js_chunk_load",
  "js_error", "unknown",
] as const;

export const PATH_TRAITS = [
  "plain", "non_ascii", "decomposed", "non_ascii_home", "emoji", "special_chars", "spaces",
  "trailing_dot_space", "long_path", "network_share", "external_drive", "synced_folder",
  "content_uri",
] as const;

export const EXTENSIONS = [
  "wav", "wave", "aif", "aiff", "mp3", "m4a", "aac", "flac", "ogg", "opus", "wma", "caf",
  "mp4", "mov", "mkv", "avi", "webm", "m4v", "png", "jpg", "jpeg", "webp", "gif", "heic",
  "ltsession", "ltset", "ltpkg", "lttemplate", "als", "rpp", "zip", "json", "mid", "midi",
  "pdf", "txt", "cho", "chordpro", "xml", "docx", "other",
] as const;

export const HINT_WORDS = [
  "abort", "aborted", "access", "account", "active", "address", "already", "analysis", "answer",
  "archive", "args", "argument", "arrangement", "asset", "audio", "automation", "available",
  "backend", "bad", "bind", "block", "body", "boundary", "bounds", "buffer", "bytes", "cache",
  "callback", "cannot", "channel", "channels", "chart", "clip", "closed", "code", "codec",
  "command", "config", "configured", "connect", "connected", "connection", "contents", "context",
  "copy", "corrupt", "could", "create", "cue", "data", "decode", "decoded", "decoder", "decoding",
  "deleted", "denied", "device", "dialog", "different", "directory", "disconnected", "disk", "dns",
  "download", "driver", "duplicate", "duration", "empty", "encode", "encoder", "end", "engine",
  "eof", "error", "event", "exceeded", "executable", "exist", "exists", "expected", "expired",
  "export", "failed", "failure", "falls", "field", "file", "files", "find", "folder", "format",
  "found", "frame", "function", "handle", "header", "host", "import", "index", "initialized",
  "input", "instance", "internal", "invalid", "json", "key", "large", "length", "library",
  "limit", "load", "loaded", "lock", "locked", "long", "lost", "manifest", "marker", "media",
  "memory", "metadata", "method", "midi", "missing", "mode", "model", "module", "monitor", "mpv",
  "name", "network", "no", "none", "not", "null", "object", "of", "offset", "open", "operation",
  "option", "order", "out", "output", "outside", "overlap", "package", "packet", "panic", "parse",
  "path", "peer", "permission", "picker", "pipe", "poisoned", "port", "position", "prepare",
  "process", "project", "property", "provider", "range", "rate", "read", "reading", "refused",
  "region", "remote", "rename", "request", "required", "reset", "resolve", "resource", "response",
  "result", "return", "returned", "sample", "samples", "save", "section", "server", "session",
  "size", "snapshot", "song", "source", "space", "spans", "stage", "stale", "start", "state",
  "status", "stopped", "storage", "stream", "string", "support", "supported", "system", "tempo",
  "template", "thread", "time", "timed", "timeout", "token", "too", "track", "transport", "type",
  "unavailable", "undefined", "unexpected", "unknown", "unreachable", "unsupported", "update",
  "upload", "url", "valid", "value", "version", "video", "volume", "waveform", "with", "without",
  "worker", "write", "writing", "wrong", "zero", "zip",
  // Spanish: part of the backend writes its messages in it.
  "abrir", "acceso", "archivo", "archivos", "audio", "cargada", "cargar", "carpeta", "crear",
  "datos", "destino", "disco", "dispositivo", "encontrado", "encontrar", "escribir", "espacio",
  "existe", "fichero", "formato", "guardar", "invalida", "invalido", "leer", "memoria", "nombre",
  "permiso", "programa", "proyecto", "pudo", "responde", "ruta", "sesion", "sin", "soportada",
  "soportado", "ya",
] as const;

/**
 * What to do about each code. Kept on the server so that a code can change
 * category without releasing the app.
 *
 * - `fixable`: ours until proven otherwise.
 * - `user`: the app refused something it is meant to refuse.
 * - `environment`: the disk, the network, permissions, hardware.
 * - `unclassified`: no rule recognised the message; its hint says what to add.
 */
export const CATEGORIES = ["fixable", "user", "environment", "unclassified"] as const;
export type Category = (typeof CATEGORIES)[number];

const USER: ReadonlySet<string> = new Set([
  "no_room", "unsupported_format", "unsupported_version", "invalid_name", "empty_selection",
  "read_only", "structure_locked", "forbidden", "transport_locked", "no_song_loaded",
  "already_exists", "already_running", "invalid_input", "not_configured",
]);
const ENVIRONMENT: ReadonlySet<string> = new Set([
  "disk_full", "storage_full", "file_too_large", "network", "timeout", "permission_denied",
  "file_in_use", "file_not_found", "quota_exceeded", "not_connected", "device_error",
  "sample_rate", "port_in_use", "rate_limited", "http_error", "out_of_memory",
  "unsupported_hardware",
]);

export function categoryOf(code: string): Category {
  if (USER.has(code)) return "user";
  if (ENVIRONMENT.has(code)) return "environment";
  if (code === "unknown" || code === "io_error" || code === "") return "unclassified";
  return "fixable";
}

export type OperationRow = {
  operation: string;
  command: string;
  source: string;
  outcome: string;
  code: string;
  osCode: number | null;
  hint: string;
  site: string;
  traits: string[];
  extension: string;
  count: number;
};

const OPERATION_SET: ReadonlySet<string> = new Set(OPERATIONS);
const OUTCOME_SET: ReadonlySet<string> = new Set(OUTCOMES);
const SOURCE_SET: ReadonlySet<string> = new Set(SOURCES);
const CODE_SET: ReadonlySet<string> = new Set(ERROR_CODES);
const TRAIT_SET: ReadonlySet<string> = new Set(PATH_TRAITS);
const EXTENSION_SET: ReadonlySet<string> = new Set(EXTENSIONS);
const HINT_SET: ReadonlySet<string> = new Set(["*", ...HINT_WORDS]);

const isIn = (set: ReadonlySet<string>, value: unknown): value is string =>
  typeof value === "string" && set.has(value);

/** Checks one row field by field; anything outside the vocabulary drops it. */
export function parseOperationRow(value: unknown): OperationRow | null {
  if (!value || typeof value !== "object") return null;
  const row = value as Record<string, unknown>;
  const failed = row.outcome === "error" || row.outcome === "degraded";
  if (!isIn(OPERATION_SET, row.operation) || !isIn(OUTCOME_SET, row.outcome)) return null;
  if (!isIn(SOURCE_SET, row.source)) return null;
  if (typeof row.command !== "string" || !/^[a-z0-9_]{0,64}$/.test(row.command)) return null;
  if (row.code !== "" && !isIn(CODE_SET, row.code)) return null;
  if (failed && row.code === "") return null;
  if (row.osCode !== null && !(Number.isInteger(row.osCode) && Math.abs(row.osCode as number) < 1e6)) {
    return null;
  }
  if (typeof row.hint !== "string" || row.hint.length > 200) return null;
  const words = row.hint === "" ? [] : row.hint.split(" ");
  if (words.length > 12 || !words.every((word) => HINT_SET.has(word))) return null;
  if (
    typeof row.site !== "string" ||
    !/^(?:[A-Za-z0-9_.-]{1,60}\.(?:rs|cpp|mm|m?js|tsx?):\d{1,7}(?::\d{1,7})?)?$/.test(row.site)
  ) {
    return null;
  }
  if (!Array.isArray(row.traits) || row.traits.length > PATH_TRAITS.length) return null;
  if (!row.traits.every((trait) => isIn(TRAIT_SET, trait))) return null;
  if (row.extension !== "" && !isIn(EXTENSION_SET, row.extension)) return null;
  if (!Number.isInteger(row.count) || (row.count as number) < 1) return null;
  return {
    operation: row.operation,
    command: row.command,
    source: row.source,
    outcome: row.outcome,
    code: row.code as string,
    osCode: row.osCode as number | null,
    hint: row.hint,
    site: row.site,
    traits: [...new Set(row.traits as string[])].sort(),
    extension: row.extension as string,
    count: Math.min(10_000, row.count as number),
  };
}
