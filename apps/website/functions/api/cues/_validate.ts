/**
 * Validation of a `.ltcues` pack and of the metadata sent with it. Pure: no
 * Cloudflare types and no imports, so `node --test` can load it directly.
 *
 * Mirrors the closed vocabulary of `crates/libretracks-core/src/cue_library.rs`
 * (`CuePack`, `CueBody`, `PortableAction`) and of `automation.rs`. When a new
 * action is added to the format, add it here too, or the server rejects it.
 */

export const MAX_PACK_BYTES = 256 * 1024;
export const MAX_ITEMS = 200;
export const MAX_RULES = 200;
export const CUE_PACK_FORMAT = "libretracks-cues";
export const KNOWN_FORMAT_VERSION = 1;
export const LICENSES = ["CC0", "CC-BY-4.0"] as const;

const BODY_TYPES = new Set(["midi", "automation"]);
const PORTABLE_ACTIONS = new Set([
  "jump",
  "setTrackMute",
  "setTrackSolo",
  "setTrackMix",
  "setTrackEq",
  "setTrackEqEnabled",
  "applyScene",
  "setPad",
  "plain",
]);
/** `plain` carries an action with no session references. */
const PLAIN_ACTIONS = new Set(["setMetronome", "setVoiceGuide", "setSongVolume", "startVamp"]);
/** Keys that would carry a path or a session id: never in a portable pack. */
const FORBIDDEN_KEYS = new Set([
  "path",
  "filepath",
  "file",
  "filename",
  "uri",
  "url",
  "sessionid",
  "trackid",
  "regionid",
  "clipid",
  "songid",
]);

export type ValidationFailure = { ok: false; code: string; message: string };
export type ValidatedPack = {
  ok: true;
  pack: Record<string, unknown>;
  cueCount: number;
  ruleCount: number;
  bytes: number;
};
export type PackMetadata = {
  name: string;
  description: string;
  author: string;
  license: string;
  tags: string[];
  lang: string;
};

const fail = (code: string, message: string): ValidationFailure => ({ ok: false, code, message });

/** Lowercase, no diacritics, so "Pornografía" and "pornografia" match one word. */
export function fold(text: string): string {
  return text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

const LINK = /(https?:\/\/|www\.|file:\/\/|ftp:\/\/|\b[a-z0-9-]+\.(com|net|org|io|ly|me|app|xyz|ru|tk)\b)/i;
const PATH = /(^[a-z]:[\\/]|^\\\\|^\/(users|home|var|etc|mnt|volumes)\/|[\\/]users[\\/])/i;

/** Returns the failure for a string with a link, a path or a blocked word. */
export function checkText(text: string, blocked: string[], where: string): ValidationFailure | null {
  if (LINK.test(text)) return fail("link_not_allowed", `Links are not allowed (${where}).`);
  if (PATH.test(text)) return fail("path_not_allowed", `Paths are not allowed (${where}).`);
  const folded = fold(text);
  for (const word of blocked) {
    if (word && folded.includes(fold(word))) {
      return fail("blocked_word", `The text (${where}) contains a word that is not allowed.`);
    }
  }
  return null;
}

function walk(value: unknown, blocked: string[], where: string): ValidationFailure | null {
  if (typeof value === "string") {
    if (value.length > 500) return fail("text_too_long", `A text in ${where} is too long.`);
    return checkText(value, blocked, where);
  }
  if (Array.isArray(value)) {
    for (const entry of value) {
      const problem = walk(entry, blocked, where);
      if (problem) return problem;
    }
    return null;
  }
  if (value && typeof value === "object") {
    for (const [key, entry] of Object.entries(value)) {
      if (FORBIDDEN_KEYS.has(key.toLowerCase())) {
        return fail("forbidden_field", `The field "${key}" is not allowed in a shared pack.`);
      }
      const problem = walk(entry, blocked, where);
      if (problem) return problem;
    }
  }
  return null;
}

function checkActions(actions: unknown): ValidationFailure | null {
  if (!Array.isArray(actions)) return fail("bad_format", "An automation cue has no list of actions.");
  for (const action of actions) {
    const type = (action as { type?: unknown } | null)?.type;
    if (typeof type !== "string" || !PORTABLE_ACTIONS.has(type)) {
      return fail("forbidden_action", `The action "${String(type)}" is not allowed.`);
    }
    if (type === "plain") {
      const inner = (action as { action?: { type?: unknown } }).action?.type;
      if (typeof inner !== "string" || !PLAIN_ACTIONS.has(inner)) {
        return fail("forbidden_action", `The action "${String(inner)}" is not allowed.`);
      }
    }
  }
  return null;
}

export function validateMetadata(input: unknown, blocked: string[]): PackMetadata | ValidationFailure {
  const meta = (input ?? {}) as Record<string, unknown>;
  const text = (value: unknown) => (typeof value === "string" ? value.trim() : "");
  const name = text(meta.name);
  const description = text(meta.description);
  const author = text(meta.author);
  const license = text(meta.license);
  const lang = text(meta.lang);
  const tags = Array.isArray(meta.tags) ? meta.tags.map((tag) => text(tag)).filter(Boolean) : [];

  if (!(LICENSES as readonly string[]).includes(license)) {
    return fail("license_required", "Pick an open license: CC0 or CC BY 4.0.");
  }
  if (!name || name.length > 60) return fail("bad_metadata", "The name is required and at most 60 characters.");
  if (description.length > 500) return fail("bad_metadata", "The description is at most 500 characters.");
  if (!author || author.length > 40) return fail("bad_metadata", "The author is required and at most 40 characters.");
  if (lang.length > 8) return fail("bad_metadata", "The language code is too long.");
  if (tags.length > 8 || tags.some((tag) => tag.length > 24)) {
    return fail("bad_metadata", "At most 8 tags of 24 characters.");
  }
  for (const [where, value] of [["name", name], ["description", description], ["author", author], ["tags", tags.join(" ")]] as const) {
    const problem = checkText(value, blocked, where);
    if (problem) return problem;
  }
  return { name, description, author, license, tags, lang };
}

export function validatePack(raw: string, blocked: string[]): ValidatedPack | ValidationFailure {
  const bytes = new TextEncoder().encode(raw).length;
  if (bytes > MAX_PACK_BYTES) {
    return fail("too_large", `The pack is ${Math.ceil(bytes / 1024)} KB; the limit is ${MAX_PACK_BYTES / 1024} KB.`);
  }
  let pack: Record<string, unknown>;
  try {
    pack = JSON.parse(raw);
  } catch {
    return fail("invalid_json", "The file is not valid JSON.");
  }
  if (!pack || typeof pack !== "object" || Array.isArray(pack) || pack.format !== CUE_PACK_FORMAT) {
    return fail("bad_format", "It is not a LibreTracks cue pack (.ltcues).");
  }
  if (!Number.isInteger(pack.version) || (pack.version as number) < 1 || (pack.version as number) > KNOWN_FORMAT_VERSION) {
    return fail("unknown_version", "This pack was made with a format version this service does not know.");
  }
  const items = pack.items;
  const rules = pack.rules ?? [];
  if (!Array.isArray(items) || !Array.isArray(rules) || (pack.scenes !== undefined && !Array.isArray(pack.scenes))) {
    return fail("bad_format", "The pack has no list of cues or rules.");
  }
  if (items.length === 0) return fail("empty_pack", "The pack has no cues.");
  if (items.length > MAX_ITEMS || rules.length > MAX_RULES) {
    return fail("too_many_items", `At most ${MAX_ITEMS} cues and ${MAX_RULES} rules.`);
  }
  for (const item of items as Array<Record<string, unknown>>) {
    const body = item?.body as { type?: unknown; actions?: unknown } | undefined;
    if (!item || typeof item.id !== "string" || typeof item.name !== "string" || item.name.length > 60) {
      return fail("bad_format", "A cue has no id or its name is longer than 60 characters.");
    }
    if (!body || typeof body.type !== "string" || !BODY_TYPES.has(body.type)) {
      return fail("forbidden_action", "A cue has a type that is not allowed.");
    }
    if (body.type === "automation") {
      const problem = checkActions(body.actions);
      if (problem) return problem;
    }
  }
  const problem = walk(pack, blocked, "the pack");
  if (problem) return problem;
  return { ok: true, pack, cueCount: items.length, ruleCount: rules.length, bytes };
}
