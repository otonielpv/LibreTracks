// Talks to the Google Play Developer API (androidpublisher v3) for the
// `build-android` job in .github/workflows/release.yml. Two commands:
//
//   node scripts/google-play.mjs check
//     Fails if the versionCode pinned in tauri.android.conf.json is not higher
//     than every bundle Play already has. Runs BEFORE the NDK build: Play
//     rejects a duplicate versionCode only at upload time, and the pin does not
//     follow the version string (see docs/RELEASE_PROCESS.md, step 4), so a
//     forgotten bump would otherwise cost the whole build to find out.
//
//   node scripts/google-play.mjs upload <file.aab> <track>
//     Uploads the bundle in one edit. With `library` it is only uploaded: no
//     release is created, and the production release is put together by hand
//     in Play Console (Create release -> Add from library). With a track
//     (internal, alpha, beta, production) it is also assigned to it; testing
//     tracks roll out at once, production is left as a DRAFT so sending it to
//     review stays a decision made by hand, as with the App Store.
//
//   node scripts/google-play.mjs release <track> <notes-file> [--submit] [--version-code N]
//     Puts an ALREADY uploaded bundle (the pinned versionCode, or --version-code)
//     on a track WITH its release notes, read from a play-release-notes.txt
//     (<es-ES>...</es-ES> blocks, 500 characters each). Without --submit the
//     production release stays a draft; with it the release is completed, which
//     is what sends it to review in Play Console.
//
// Credentials come from PLAY_SERVICE_ACCOUNT_JSON (the whole key file of the
// github-play-upload service account, invited in Play Console with release
// permissions). No dependencies on purpose: the key never passes through a
// third-party action, and the OAuth exchange is a single signed JWT.

import { createSign } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const PACKAGE_NAME = "com.libretracks.app";
const API = `https://androidpublisher.googleapis.com/androidpublisher/v3/applications/${PACKAGE_NAME}`;
const UPLOAD_API = `https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications/${PACKAGE_NAME}`;
const TRACKS = ["library", "internal", "alpha", "beta", "production"];

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const fail = (message) => {
  console.error(`::error::${message}`);
  process.exit(1);
};

const readServiceAccount = () => {
  const raw = process.env.PLAY_SERVICE_ACCOUNT_JSON;
  if (!raw) fail("PLAY_SERVICE_ACCOUNT_JSON is not set.");
  try {
    return JSON.parse(raw);
  } catch {
    fail("PLAY_SERVICE_ACCOUNT_JSON is not valid JSON; paste the whole key file, braces included.");
  }
};

const accessToken = async ({ client_email, private_key, token_uri }) => {
  const now = Math.floor(Date.now() / 1000);
  const b64 = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const unsigned = `${b64({ alg: "RS256", typ: "JWT" })}.${b64({
    iss: client_email,
    scope: "https://www.googleapis.com/auth/androidpublisher",
    aud: token_uri,
    iat: now,
    exp: now + 3600,
  })}`;
  const signature = createSign("RSA-SHA256").update(unsigned).sign(private_key, "base64url");
  const response = await fetch(token_uri, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer",
      assertion: `${unsigned}.${signature}`,
    }),
  });
  const body = await response.json();
  if (!response.ok) throw new Error(`OAuth token exchange failed: ${JSON.stringify(body)}`);
  return body.access_token;
};

const client = (token) => async (method, url, { json, data, contentType } = {}) => {
  const headers = { Authorization: `Bearer ${token}` };
  let body;
  if (json !== undefined) {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(json);
  } else if (data !== undefined) {
    headers["Content-Type"] = contentType;
    body = data;
  }
  const response = await fetch(url, { method, headers, body });
  const text = await response.text();
  if (!response.ok) {
    // A 403 right after inviting the service account is usually the
    // permission still propagating (it can take up to a day and a half).
    throw new Error(`${method} ${url} -> ${response.status}: ${text}`);
  }
  return text ? JSON.parse(text) : {};
};

const pinnedVersionCode = () => {
  const conf = JSON.parse(
    readFileSync(path.join(repoRoot, "apps/desktop/src-tauri/tauri.android.conf.json"), "utf8"),
  );
  const code = conf?.bundle?.android?.versionCode;
  if (!Number.isInteger(code)) fail("tauri.android.conf.json has no integer bundle.android.versionCode.");
  return code;
};

// Highest versionCode Play knows, from the uploaded bundles AND the tracks:
// a code stays taken after its release is superseded or halted.
const highestKnownVersionCode = async (call, editId) => {
  const bundles = await call("GET", `${API}/edits/${editId}/bundles`);
  const tracks = await call("GET", `${API}/edits/${editId}/tracks`);
  const codes = [
    ...(bundles.bundles ?? []).map((bundle) => Number(bundle.versionCode)),
    ...(tracks.tracks ?? []).flatMap((track) =>
      (track.releases ?? []).flatMap((release) => (release.versionCodes ?? []).map(Number)),
    ),
  ];
  return codes.length ? Math.max(...codes) : 0;
};

const check = async (call) => {
  const pinned = pinnedVersionCode();
  const edit = await call("POST", `${API}/edits`, { json: {} });
  try {
    const highest = await highestKnownVersionCode(call, edit.id);
    if (pinned <= highest) {
      throw new Error(
        `versionCode ${pinned} in tauri.android.conf.json is not above ${highest}, the highest Play already has. ` +
          "Bump bundle.android.versionCode (major*1000000 + minor*1000 + counter).",
      );
    }
    console.log(`versionCode ${pinned} is free (Play's highest is ${highest}).`);
  } finally {
    await call("DELETE", `${API}/edits/${edit.id}`);
  }
};

const upload = async (call, aabPath, track) => {
  if (!aabPath || !TRACKS.includes(track)) {
    fail(`usage: google-play.mjs upload <file.aab> <${TRACKS.join("|")}>`);
  }
  const sizeMb = (statSync(aabPath).size / 1024 / 1024).toFixed(1);
  const edit = await call("POST", `${API}/edits`, { json: {} });
  let committed = false;
  try {
    console.log(`Uploading ${path.basename(aabPath)} (${sizeMb} MB)...`);
    const bundle = await call("POST", `${UPLOAD_API}/edits/${edit.id}/bundles?uploadType=media`, {
      data: readFileSync(aabPath),
      contentType: "application/octet-stream",
    });
    const versionName = JSON.parse(
      readFileSync(path.join(repoRoot, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"),
    ).version;
    if (track === "library") {
      await call("POST", `${API}/edits/${edit.id}:commit`);
      committed = true;
      console.log(`Uploaded versionCode ${bundle.versionCode} (${versionName}) to the bundle library, no release created.`);
      console.log("In Play Console: Production -> Create new release -> Add from library.");
      return;
    }
    const status = track === "production" ? "draft" : "completed";
    await call("PUT", `${API}/edits/${edit.id}/tracks/${track}`, {
      json: {
        track,
        releases: [{ name: versionName, versionCodes: [String(bundle.versionCode)], status }],
      },
    });
    await call("POST", `${API}/edits/${edit.id}:commit`);
    committed = true;
    console.log(`Committed versionCode ${bundle.versionCode} (${versionName}) to '${track}' as ${status}.`);
    if (status === "draft") {
      console.log("Production release is a draft: add the release notes and send it to review in Play Console.");
    }
  } finally {
    // An uncommitted edit would expire on its own, but delete it so a failed
    // run leaves the console exactly as it found it.
    if (!committed) await call("DELETE", `${API}/edits/${edit.id}`).catch(() => {});
  }
};

// Parses the `<es-ES>...</es-ES>` blocks of play-release-notes.txt into the
// releaseNotes array of the Play API. Play rejects a note over 500 characters.
const parseReleaseNotes = (text) => {
  const notes = [];
  for (const match of text.matchAll(/<([a-z]{2,3}-[A-Za-z0-9]+)>\s*([\s\S]*?)\s*<\/\1>/g)) {
    const body = match[2].trim();
    const length = [...body].length;
    if (length > 500) throw new Error(`Release notes for ${match[1]} are ${length} characters; Play allows 500.`);
    notes.push({ language: match[1], text: body });
  }
  if (!notes.length) throw new Error("No <locale>...</locale> blocks found in the release notes file.");
  return notes;
};

const release = async (call, track, notesFile, flags) => {
  if (!TRACKS.includes(track) || track === "library" || !notesFile) {
    fail("usage: google-play.mjs release <internal|alpha|beta|production> <notes-file> [--submit] [--version-code N]");
  }
  const submit = flags.includes("--submit");
  const codeFlag = flags.indexOf("--version-code");
  const versionCode = codeFlag >= 0 ? Number(flags[codeFlag + 1]) : pinnedVersionCode();
  if (!Number.isInteger(versionCode)) fail("--version-code needs an integer.");
  const releaseNotes = parseReleaseNotes(readFileSync(notesFile, "utf8"));
  const versionName = JSON.parse(
    readFileSync(path.join(repoRoot, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"),
  ).version;
  const edit = await call("POST", `${API}/edits`, { json: {} });
  let committed = false;
  try {
    const bundles = await call("GET", `${API}/edits/${edit.id}/bundles`);
    const known = (bundles.bundles ?? []).map((bundle) => Number(bundle.versionCode));
    if (!known.includes(versionCode)) {
      throw new Error(`Play has no bundle with versionCode ${versionCode} (it has ${known.join(", ") || "none"}). Run Android Release first.`);
    }
    const status = track === "production" && !submit ? "draft" : "completed";
    await call("PUT", `${API}/edits/${edit.id}/tracks/${track}`, {
      json: { track, releases: [{ name: versionName, versionCodes: [String(versionCode)], status, releaseNotes }] },
    });
    await call("POST", `${API}/edits/${edit.id}:commit`);
    committed = true;
    console.log(`versionCode ${versionCode} (${versionName}) on '${track}' as ${status}, notes in ${releaseNotes.map((n) => n.language).join(", ")}.`);
    if (status === "completed" && track === "production") console.log("Sent to review: Play publishes it when review passes.");
    else if (status === "draft") console.log("Left as a draft: send it to review in Play Console, or re-run with submit.");
  } finally {
    if (!committed) await call("DELETE", `${API}/edits/${edit.id}`).catch(() => {});
  }
};

const [command, ...args] = process.argv.slice(2);
if (!["check", "upload", "release"].includes(command)) {
  fail("usage: google-play.mjs check | upload <file.aab> <track> | release <track> <notes-file> [--submit]");
}
try {
  const call = client(await accessToken(readServiceAccount()));
  if (command === "check") await check(call);
  else if (command === "release") await release(call, args[0], args[1], args.slice(2));
  else await upload(call, ...args);
} catch (error) {
  fail(error.message);
}
