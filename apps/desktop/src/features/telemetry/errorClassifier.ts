import {
  EXTENSIONS,
  HINT_WORDS,
  type ErrorCode,
  type PathTrait,
} from "./operationTaxonomy";

/**
 * Turns an error into closed values. Runs entirely on the device: the message
 * and the paths go in, and only codes, yes/no traits and generic words of a
 * fixed vocabulary come out.
 */

export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === "object") {
    // Typed errors of our own crates cross as `{ kind, detail... }`.
    const fields = error as Record<string, unknown>;
    return ["kind", "code", "status", "message", "detail"]
      .map((key) => fields[key])
      .filter((value) => typeof value === "string" || typeof value === "number")
      .map((value) => String(value).replace(/([a-z])([A-Z])/g, "$1 $2"))
      .join(" ");
  }
  return "";
}

// The same number means different things on each family. Windows translates the
// text of these errors to the system language, so the number is the only part
// that can be trusted.
const WINDOWS_CODES: Record<number, ErrorCode> = {
  2: "file_not_found", 3: "file_not_found", 5: "permission_denied", 8: "out_of_memory",
  13: "data_corrupt", 14: "out_of_memory", 15: "file_not_found", 19: "permission_denied",
  21: "device_error", 32: "file_in_use", 33: "file_in_use", 38: "data_corrupt", 39: "disk_full",
  53: "network", 64: "network", 67: "network", 80: "already_exists", 87: "invalid_arguments",
  112: "disk_full", 121: "timeout", 123: "path_invalid", 161: "path_invalid",
  183: "already_exists", 206: "path_too_long", 223: "file_too_large", 267: "path_invalid",
  1117: "io_error", 1224: "file_in_use", 1392: "data_corrupt", 1455: "out_of_memory",
  10013: "permission_denied", 10048: "port_in_use", 10051: "network", 10053: "network",
  10054: "network", 10060: "timeout", 10061: "network", 10065: "network", 11001: "network",
};
const UNIX_CODES: Record<number, ErrorCode> = {
  1: "permission_denied", 2: "file_not_found", 5: "io_error", 12: "out_of_memory",
  13: "permission_denied", 16: "file_in_use", 17: "already_exists", 20: "path_invalid",
  21: "path_invalid", 22: "invalid_arguments", 24: "io_error", 27: "file_too_large",
  28: "disk_full", 30: "permission_denied", 32: "network",
};
const LINUX_CODES: Record<number, ErrorCode> = {
  36: "path_too_long", 84: "path_invalid", 98: "port_in_use", 101: "network", 104: "network",
  110: "timeout", 111: "network", 113: "network", 122: "disk_full",
};
const APPLE_CODES: Record<number, ErrorCode> = {
  48: "port_in_use", 51: "network", 54: "network", 60: "timeout", 61: "network",
  63: "path_too_long", 65: "network", 69: "disk_full", 92: "path_invalid",
};

export type OsFamily = "windows" | "apple" | "linux";

export function osFamily(userAgent = typeof navigator === "undefined" ? "" : navigator.userAgent): OsFamily {
  if (/windows/i.test(userAgent)) return "windows";
  if (/macintosh|mac os|iphone|ipad/i.test(userAgent)) return "apple";
  return "linux";
}

function codeForOs(osCode: number, os: OsFamily): ErrorCode | undefined {
  if (os === "windows") return WINDOWS_CODES[osCode];
  return UNIX_CODES[osCode] ?? (os === "apple" ? APPLE_CODES : LINUX_CODES)[osCode];
}

// Matched against the lower-cased message without accents. First match wins,
// so the specific wording of our own errors comes before the generic one.
const PATTERNS: Array<[RegExp, ErrorCode]> = [
  [/reference read only/, "read_only"],
  [/song structure locked/, "structure_locked"],
  [/following the main/, "transport_locked"],
  [/guest:(forbidden|notavailable)/, "forbidden"],
  [/no song is loaded|no hay (ninguna )?cancion|no session (is )?(open|loaded)/, "no_song_loaded"],
  [/insufficient disk space|no space left|disk (is )?full|espacio insuficiente|sin espacio|disco (esta )?lleno|not enough space on/, "disk_full"],
  [/not enough space|quota|storagequota/, "quota_exceeded"],
  [/file too large/, "file_too_large"],
  [/spans the boundary|falls outside every region|would overlap|out of order or overlap|does not fit|doesn.t fit|no cabe|not enough room/, "no_room"],
  [/unsupported song format version|\.ltthumbs no soportada|newer version|version mas (nueva|reciente)|formato anterior/, "unsupported_version"],
  [/unsupported (audio )?(format|codec|feature)|format not (supported|recogni[sz]ed)|no suitable format|formato (de audio )?no (soportado|compatible|admitido)|unsupported file/, "unsupported_format"],
  [/requires at least one|at least one (audio|block)|nothing selected|no (files|audio) selected/, "empty_selection"],
  [/folder name is empty|invalid file ?name|invalid name|nombre (no valido|invalido|vacio)/, "invalid_name"],
  [/state is unavailable|state locked|poisoned|try again later|resource busy/, "state_busy"],
  [/not configured|sin configurar/, "not_configured"],
  [/not connected|sign in again|invalid_grant|unauthorized|account is not|http 401/, "not_connected"],
  [/no access to|may not edit|http 403|forbidden|sin permiso|permission denied|access is denied|acceso denegado|operation not permitted|notallowed/, "permission_denied"],
  [/asked to wait|rate limit|too many requests|http 429/, "rate_limited"],
  [/returned http \d|http (status|error)|status code \d|http [45]\d\d/, "http_error"],
  [/address already in use|port .*(unavailable|in use)/, "port_in_use"],
  [/file is being used|used by another process|sharing violation|text file busy/, "file_in_use"],
  [/no such file|file not found|cannot find the (file|path)|does not exist|no existe|archivo no encontrado|no se (pudo|puede) encontrar/, "file_not_found"],
  [/file ?name too long|path too long/, "path_too_long"],
  [/timed out|timeout|no respondio a tiempo|deadline/, "timeout"],
  [/network|connection (refused|reset|closed|aborted)|dns|error sending request|failed to fetch|load failed|no se puede conectar|unreachable|broken pipe|\btls\b|certificate/, "network"],
  [/out of memory|cannot allocate|memory allocation/, "out_of_memory"],
  [/\d+ hz\b/, "sample_rate"],
  [/cpu lacks|not supported on this (cpu|device)|no admite/, "unsupported_hardware"],
  [/libmpv no disponible|worker is\s+missing|no executable|library .*not (found|loaded)|not available in this build/, "component_missing"],
  [/audio device error|audio devices? (could not|lost)|device (is )?(not available|unavailable|lost|removed|failed)|no (audio |output )?device|\[audio-driver\]|\basio\b|wasapi|coreaudio|aaudio|oboe/, "device_error"],
  [/panic at|panicked/, "rust_panic"],
  [/command .*not found/, "command_missing"],
  [/invalid args|missing required key|invalid argument/, "invalid_arguments"],
  [/invalid package|waveform summary is invalid|json error|expected value at|eof while|trailing characters|missing field|invalid type|zip|corrupt|truncado|not a valid|invalid data|crc/, "data_corrupt"],
  [/decode|decoding|wav error|end of stream|unexpected end|malformed|demux|symphonia|decodific/, "decode_failed"],
  [/invalid or unknown command|engine not initialized|invalid engine handle|serialization error/, "engine_command"],
  [/audio command failed|audio engine error|engine|mpv/, "engine_error"],
  [/already (running|initialized|in progress)|ya se esta/, "already_running"],
  [/already exists|ya existe/, "already_exists"],
  [/song is invalid|references unknown|duplicate .* id|contains a cycle|has invalid|cannot target|must target|cannot parent|must be parented/, "validation_failed"],
  [/(clip|cue|track|region|section|marker|asset|arrangement|item|pattern|pad|scene|kit|song).*not found|unknown (section|track|clip)|no encontrad/, "entity_not_found"],
  [/chart-pdf-no-text/, "unsupported_format"],
  [/incomplete|is invalid|must be|invalid|non-finite|no valid/, "invalid_input"],
  [/io error|input\/output|i\/o|system error|read error/, "io_error"],
];

const CANCELLED = /cancell?ed|cancelad|aborterror|the user aborted/;

const stripAccents = (text: string) => text.normalize("NFD").replace(/[̀-ͯ]/g, "");

export type Classification = {
  cancelled: boolean;
  code: ErrorCode;
  osCode: number | null;
  hint: string;
};

export function classifyMessage(message: string, os: OsFamily = osFamily()): Classification {
  const text = stripAccents(message).toLowerCase();
  const osMatch = /\(os error (-?\d{1,6})\)/.exec(text);
  const osCode = osMatch ? Number(osMatch[1]) : null;
  // Matching runs on text without paths, so a song called "Timeout.wav" does
  // not decide the code of its own failure.
  const plain = withoutPrivateText(text);
  const code =
    (osCode !== null ? codeForOs(osCode, os) : undefined) ??
    PATTERNS.find(([pattern]) => pattern.test(plain))?.[1] ??
    (osCode !== null ? "io_error" : "unknown");
  return { cancelled: CANCELLED.test(plain), code, osCode, hint: errorHint(message) };
}

const JS_CODES: Record<string, ErrorCode> = {
  TypeError: "js_type_error",
  ReferenceError: "js_reference_error",
  RangeError: "js_range_error",
  SyntaxError: "js_syntax_error",
  QuotaExceededError: "storage_full",
  NotAllowedError: "permission_denied",
};

/** For exceptions: the type says more than the text, except when it is generic. */
export function classifyError(error: unknown, os: OsFamily = osFamily()): Classification {
  const message = errorText(error);
  const result = classifyMessage(message, os);
  if (typeof error !== "object" || error === null || !("name" in error)) return result;
  const name = String((error as { name: unknown }).name);
  if (name === "AbortError") return { ...result, cancelled: true };
  if (/dynamically imported module|importing a module script/i.test(message)) {
    return { ...result, code: "js_chunk_load" };
  }
  // WebKit and Chromium report a dead network as a TypeError.
  if (name === "TypeError" && result.code === "network") return result;
  const named = JS_CODES[name];
  if (named) return { ...result, code: named };
  return result;
}

/** Drops quoted text, URLs, paths, file names and identifiers. */
function withoutPrivateText(text: string): string {
  return text
    .replace(/["“”«»`][^"“”«»`]*["“”«»`]/g, " * ")
    .replace(/(^|[\s(:])'[^']*'(?=$|[\s,.;:)])/g, "$1 * ")
    .replace(/\b[a-z][a-z0-9+.-]*:\/\/\S+/gi, " * ")
    // From a drive or a root up to the next clear separator: paths contain spaces.
    .replace(/(?:\b[a-z]:[\\/]|\\\\|(?:^|(?<=[\s(:]))[~.]{0,2}\/)[^:;()—\n]*/gi, " * ")
    .replace(/\S+\.(?:[a-z][a-z0-9]{1,9})(?=$|[\s,;:)])/gi, " * ");
}

const VOCABULARY = new Set<string>(HINT_WORDS);
const MAX_HINT_WORDS = 12;

export function errorHint(message: string): string {
  const firstLine = message.split("\n", 1)[0].slice(0, 600);
  const words =
    withoutPrivateText(stripAccents(firstLine).toLowerCase()).match(/[\p{L}]+|\*/gu) ?? [];
  const hint: string[] = [];
  for (const word of words) {
    const next = VOCABULARY.has(word) ? word : "*";
    if (next === "*" && hint[hint.length - 1] === "*") continue;
    hint.push(next);
    if (hint.length === MAX_HINT_WORDS) break;
  }
  return hint.some((word) => word !== "*") ? hint.join(" ") : "";
}

/** `chunk.js:12:345` of the first frame: a position in our own bundle. */
export function errorSite(error: unknown): string {
  const stack = error instanceof Error ? (error.stack ?? "") : "";
  const match = /([\w.-]{1,60}\.(?:m?js|tsx?)):(\d{1,7})(?::(\d{1,7}))?/.exec(
    stack.replace(/\?[^:\s)]*/g, ""),
  );
  return match ? `${match[1]}:${match[2]}${match[3] ? `:${match[3]}` : ""}` : "";
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

const PATH_KEY = /path|file|dir|folder|uri|root|source|destination/i;
const LOOKS_LIKE_PATH = /^(?:[a-z]:[\\/]|\\\\|\/|~\/|content:|file:)/i;
const MAX_VISITED = 400;

/** Absolute paths found in the arguments of a command. */
export function collectPaths(value: unknown): string[] {
  const paths: string[] = [];
  let visited = 0;
  const visit = (current: unknown, key: string, depth: number) => {
    if (visited++ > MAX_VISITED || paths.length >= 40) return;
    if (typeof current === "string") {
      if (current.length < 4_096 && PATH_KEY.test(key) && LOOKS_LIKE_PATH.test(current)) {
        paths.push(current);
      }
      return;
    }
    if (depth === 0 || !current || typeof current !== "object" || ArrayBuffer.isView(current)) return;
    if (Array.isArray(current)) {
      // Raw file bytes travel as arrays of numbers: nothing to see there.
      if (typeof current[0] === "number") return;
      for (const item of current.slice(0, 40)) visit(item, key, depth - 1);
      return;
    }
    for (const [name, item] of Object.entries(current)) visit(item, name, depth - 1);
  };
  visit(value, "", 5);
  return paths;
}

function hasNonAscii(text: string): boolean {
  return /[^\x00-\x7f]/.test(text);
}

export function pathTraits(paths: readonly string[]): PathTrait[] {
  if (paths.length === 0) return [];
  const traits = new Set<PathTrait>();
  for (const raw of paths) {
    if (/^content:/i.test(raw)) {
      traits.add("content_uri");
      continue;
    }
    const verbatimUnc = /^\\\\\?\\UNC\\/i.test(raw);
    const path = raw.replace(/^\\\\\?\\(?:UNC\\)?/i, verbatimUnc ? "\\\\" : "");
    const segments = path.split(/[\\/]+/).filter(Boolean);
    if (hasNonAscii(path)) traits.add("non_ascii");
    if (/[̀-ͯ]/.test(path)) traits.add("decomposed");
    if (/\p{Extended_Pictographic}/u.test(path)) traits.add("emoji");
    const home = segments.findIndex((segment) => /^(users|home)$/i.test(segment));
    if (home >= 0 && home <= 1 && hasNonAscii(segments[home + 1] ?? "")) traits.add("non_ascii_home");
    if (/[#%&?*|<>'"`$;^{}[\]]/.test(path)) traits.add("special_chars");
    if (/ /.test(path)) traits.add("spaces");
    if (segments.some((segment) => /[ .]$/.test(segment) && !/^\.{1,2}$/.test(segment))) {
      traits.add("trailing_dot_space");
    }
    if (path.length > 255) traits.add("long_path");
    if (/^(\\\\|\/\/)/.test(path)) traits.add("network_share");
    if (/^\/(volumes|media|mnt|storage\/[0-9a-f]{4}-)/i.test(path) || /^[abd-z]:/i.test(path)) {
      traits.add("external_drive");
    }
    if (/onedrive|dropbox|icloud|mobile documents|google ?drive|cloudstorage/i.test(path)) {
      traits.add("synced_folder");
    }
  }
  return traits.size ? [...traits].sort() : ["plain"];
}

const KNOWN_EXTENSIONS = new Set<string>(EXTENSIONS);

/** Extension of the first path that has one, or "" without any. */
export function pathExtension(paths: readonly string[]): string {
  for (const path of paths) {
    const extension = /\.([a-z0-9]{1,9})$/i.exec(path)?.[1].toLowerCase();
    if (extension) return KNOWN_EXTENSIONS.has(extension) ? extension : "other";
  }
  return "";
}
