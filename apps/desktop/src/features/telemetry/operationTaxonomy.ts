/**
 * Closed vocabulary of the reliability telemetry (docs/TELEMETRY.md).
 *
 * Everything that leaves the device is a value from these lists, a number, or
 * the name of a command / source file of LibreTracks itself. The server keeps
 * its own copy in `apps/website/functions/api/telemetry/_operations.ts`;
 * `operationContract.test.ts` fails if they drift apart.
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
export type Operation = (typeof OPERATIONS)[number];

export const OUTCOMES = ["success", "error", "cancelled", "degraded"] as const;
export type Outcome = (typeof OUTCOMES)[number];

/** Which layer reported it. */
export const SOURCES = ["command", "backend", "flow", "js"] as const;
export type Source = (typeof SOURCES)[number];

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
export type ErrorCode = (typeof ERROR_CODES)[number];

/** Yes/no facts about a path. The path itself never leaves the device. */
export const PATH_TRAITS = [
  "plain", "non_ascii", "decomposed", "non_ascii_home", "emoji", "special_chars", "spaces",
  "trailing_dot_space", "long_path", "network_share", "external_drive", "synced_folder",
  "content_uri",
] as const;
export type PathTrait = (typeof PATH_TRAITS)[number];

export const EXTENSIONS = [
  "wav", "wave", "aif", "aiff", "mp3", "m4a", "aac", "flac", "ogg", "opus", "wma", "caf",
  "mp4", "mov", "mkv", "avi", "webm", "m4v", "png", "jpg", "jpeg", "webp", "gif", "heic",
  "ltsession", "ltset", "ltpkg", "lttemplate", "als", "rpp", "zip", "json", "mid", "midi",
  "pdf", "txt", "cho", "chordpro", "xml", "docx", "other",
] as const;

/**
 * Generic words allowed in an error hint. A message is reduced to these; any
 * other word becomes `*`, so the hint says "could not open * file" and never
 * which one. Do not add words that could be content (names, titles, places).
 */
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

/** First match wins. Order matters: specific commands before families. */
const COMMAND_OPERATIONS: Array<[RegExp, Operation]> = [
  [/^cue_community_/, "cue_community"],
  [/^(cloud_)/, "cloud"],
  [/^pco_/, "planning_center"],
  [/^(lyrics_|list_system_fonts)/, "lyrics"],
  [/^(link_)/, "network_session"],
  [/redundancy|backup_pin|trusted_backup|pilot_tone/, "redundancy"],
  [/^mcp_/, "mcp"],
  [/^engine_|audio_debug|audio_driver|audio_output|audio_settings|audio_idle/, "audio_device"],
  [/remote/, "remote"],
  [/video/, "video"],
  [/external_project/, "external_project_import"],
  [/template/, "template"],
  [/collect_files/, "collect_files"],
  [/missing/, "missing_media"],
  [/measure_song_loudness|song_region_master_gains/, "level_songs"],
  [/song_analysis|analyze_song|speech_model/, "song_analysis"],
  [/^render_song|cancel_render/, "audio_render"],
  [/waveform/, "waveform"],
  [/medley|crossfade|junction|transition_fade/, "medley"],
  [/arrangement|song_structure|sections_preview/, "arrangement"],
  [/voice_guide|track_guide/, "voice_guide"],
  [/metronome/, "metronome"],
  [/language/, "languages"],
  [/drum_kit|loop|one_shot|rhythm|pattern|user_sample/, "rhythm"],
  [/midi/, "midi"],
  [/automation/, "automation"],
  [/cue/, "cues"],
  [/(^|_)pads?(_|$)/, "pads"],
  [/(^|_)eqs?(_|$)/, "eq"],
  [/mix|region_master_gain/, "mix"],
  [/region_chart/, "charts"],
  [/^import_audio_files|^import_staged_audio|^import_picked_library|import_library_assets|pick_library_(files|audio)|pick_files_for_import/, "audio_import"],
  [/^import_song/, "song_add"],
  [/import_session|open_demo_session/, "session_import"],
  [/export_(session|reference_session)/, "session_export"],
  [/export_(region|reference)/, "song_export"],
  [/^save_project/, "project_save"],
  [/^open_project|project_load|delete_session_at|demo_session|default_sessions|session_fingerprint/, "project_open"],
  [/^create_song(_named|$)/, "project_create"],
  [/create_empty_song|create_song_region/, "song_add"],
  [/library|forget_/, "library"],
  [/clip|create_audio_tracks/, "clip_edit"],
  [/track/, "track_edit"],
  [/transport|marker_jump|region_jump|vamp|fade_out|seek/, "playback"],
  [/undo|redo/, "undo_redo"],
  [/marker|tempo|time_signature|ruler|speed|pitch|song_click/, "timeline_edit"],
  [/song/, "song_edit"],
  [/settings|storage|decoding_cache|session_folder|diagnostics_log/, "settings"],
  [/debug|diagnostic|error_log|healthcheck|latest_release|content_freshness|_snapshot$|_telemetry_|render_metric|app|store_review|orientation|firewall|open_with/, "app"],
];

export function operationForCommand(command: string): Operation {
  const name = command.replace(/^(?:start_|(?:pick_and_)(?=import_))+/, "");
  return COMMAND_OPERATIONS.find(([pattern]) => pattern.test(name))?.[1] ?? "other";
}

/**
 * Commands whose success says nothing worth counting: reads, polling and live
 * drags. Their failures are still recorded.
 */
const SUCCESS_IS_NOISE =
  /^(export_session_package|get_|list_|is_|pick_(?!and_import)|cancel_|take_|report_|append_|read_|preview_|prewarm_|midi_controller_|pause_|play_|stop_|seek_|one_shot|video_(sync|output|live_state|scrub|media)|link_guest_)|_(realtime|live|status|quota|probe|spectrum|tap_position|live_batch|live_gain|live_region_master_gain)$|^update_live_/;

export function countsAsSuccess(command: string): boolean {
  return !SUCCESS_IS_NOISE.test(command);
}
