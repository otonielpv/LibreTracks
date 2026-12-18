// Talks to the App Store Connect API for .github/workflows/store-submit.yml.
//
//   node scripts/app-store.mjs submit <version> <notes-dir> [--build N] [--submit] [--wait MIN]
//
// For an iOS version that already has a build uploaded (ios-release.yml):
//   1. finds the build (the newest VALID one of <version>, or build number N;
//      with --wait it polls up to MIN minutes while Apple still processes it),
//   2. finds or creates the App Store version <version>,
//   3. attaches the build to it,
//   4. writes "What's New" from <notes-dir>/appstore-<lang>.txt (es, en) into
//      the matching localizations,
//   5. with --submit, adds the version to a review submission and sends it.
//      Without it everything above is done and the send stays a click away.
//
// Credentials: APPLE_API_KEY (key id), APPLE_API_ISSUER and the .p8 key, read
// from APPLE_API_KEY_PATH or ~/.appstoreconnect/private_keys/AuthKey_<id>.p8,
// the same secrets ios-release.yml already uses. No dependencies on purpose.

import { createSign } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const BUNDLE_ID = "com.libretracks.app";
const API = "https://api.appstoreconnect.apple.com/v1";
const LOCALES = [{ file: "appstore-es.txt", prefix: "es", fallback: "es-ES" }, { file: "appstore-en.txt", prefix: "en", fallback: "en-US" }];

const fail = (message) => {
  console.error(`::error::${message}`);
  process.exit(1);
};

const token = () => {
  const keyId = process.env.APPLE_API_KEY;
  const issuer = process.env.APPLE_API_ISSUER;
  if (!keyId || !issuer) fail("APPLE_API_KEY and APPLE_API_ISSUER must be set.");
  const keyPath =
    process.env.APPLE_API_KEY_PATH || path.join(os.homedir(), ".appstoreconnect/private_keys", `AuthKey_${keyId}.p8`);
  if (!existsSync(keyPath)) fail(`App Store Connect key not found at ${keyPath}.`);
  const b64 = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const unsigned = `${b64({ alg: "ES256", kid: keyId, typ: "JWT" })}.${b64({
    iss: issuer,
    iat: now,
    exp: now + 15 * 60,
    aud: "appstoreconnect-v1",
  })}`;
  const signature = createSign("SHA256")
    .update(unsigned)
    .sign({ key: readFileSync(keyPath, "utf8"), dsaEncoding: "ieee-p1363" }, "base64url");
  return `${unsigned}.${signature}`;
};

const call = async (jwt, method, url, json) => {
  const response = await fetch(url.startsWith("http") ? url : `${API}${url}`, {
    method,
    headers: { Authorization: `Bearer ${jwt}`, ...(json ? { "Content-Type": "application/json" } : {}) },
    body: json ? JSON.stringify({ data: json }) : undefined,
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${method} ${url} -> ${response.status}: ${text}`);
  return text ? JSON.parse(text) : {};
};

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const findBuild = async (jwt, appId, version, buildNumber, waitMinutes) => {
  const deadline = Date.now() + waitMinutes * 60_000;
  for (;;) {
    const query = new URLSearchParams({
      "filter[app]": appId,
      "filter[preReleaseVersion.version]": version,
      sort: "-uploadedDate",
      limit: "20",
    });
    if (buildNumber) query.set("filter[version]", buildNumber);
    const { data } = await call(jwt, "GET", `/builds?${query}`);
    const valid = data.find((build) => build.attributes.processingState === "VALID" && !build.attributes.expired);
    if (valid) return valid;
    const state = data[0]?.attributes.processingState ?? "not listed yet";
    if (Date.now() >= deadline) {
      throw new Error(`No valid build for ${version}${buildNumber ? ` #${buildNumber}` : ""} (newest: ${state}). Run iOS Release with upload, then retry.`);
    }
    console.log(`Build ${state}, waiting...`);
    await sleep(60_000);
  }
};

const EDITABLE = ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "METADATA_REJECTED", "INVALID_BINARY"];

const submit = async (version, notesDir, flags) => {
  if (!version || !notesDir) fail("usage: app-store.mjs submit <version> <notes-dir> [--build N] [--submit] [--wait MIN]");
  const flagValue = (name) => (flags.includes(name) ? flags[flags.indexOf(name) + 1] : undefined);
  const jwt = token();

  const apps = await call(jwt, "GET", `/apps?filter[bundleId]=${BUNDLE_ID}`);
  const app = apps.data[0];
  if (!app) throw new Error(`No app with bundle id ${BUNDLE_ID} in App Store Connect.`);

  const build = await findBuild(jwt, app.id, version, flagValue("--build"), Number(flagValue("--wait") ?? 0));
  console.log(`Build ${build.attributes.version} of ${version} is VALID.`);

  const versions = await call(jwt, "GET", `/apps/${app.id}/appStoreVersions?filter[versionString]=${version}&filter[platform]=IOS`);
  let storeVersion = versions.data[0];
  if (!storeVersion) {
    storeVersion = (
      await call(jwt, "POST", "/appStoreVersions", {
        type: "appStoreVersions",
        attributes: { platform: "IOS", versionString: version },
        relationships: { app: { data: { type: "apps", id: app.id } } },
      })
    ).data;
    console.log(`Created App Store version ${version}.`);
  }
  const state = storeVersion.attributes.appStoreState;
  if (!EDITABLE.includes(state)) throw new Error(`App Store version ${version} is ${state}; it can no longer be edited.`);

  await call(jwt, "PATCH", `/appStoreVersions/${storeVersion.id}/relationships/build`, { type: "builds", id: build.id });
  console.log("Build attached to the version.");

  const localizations = (await call(jwt, "GET", `/appStoreVersions/${storeVersion.id}/appStoreVersionLocalizations`)).data;
  for (const { file, prefix, fallback } of LOCALES) {
    const notesPath = path.join(notesDir, file);
    if (!existsSync(notesPath)) fail(`${notesPath} is missing.`);
    const whatsNew = readFileSync(notesPath, "utf8").trim();
    if ([...whatsNew].length > 4000) fail(`${file} is over 4000 characters.`);
    const existing = localizations.find((entry) => entry.attributes.locale.toLowerCase().startsWith(prefix));
    if (existing) {
      await call(jwt, "PATCH", `/appStoreVersionLocalizations/${existing.id}`, {
        type: "appStoreVersionLocalizations",
        id: existing.id,
        attributes: { whatsNew },
      });
      console.log(`What's New set for ${existing.attributes.locale}.`);
    } else {
      await call(jwt, "POST", "/appStoreVersionLocalizations", {
        type: "appStoreVersionLocalizations",
        attributes: { locale: fallback, whatsNew },
        relationships: { appStoreVersion: { data: { type: "appStoreVersions", id: storeVersion.id } } },
      });
      console.log(`What's New set for ${fallback} (new localization; check its other fields in App Store Connect).`);
    }
  }

  if (!flags.includes("--submit")) {
    console.log("Prepared, NOT sent to review. Re-run with submit, or send it from App Store Connect.");
    return;
  }
  const open = await call(jwt, "GET", `/reviewSubmissions?filter[app]=${app.id}&filter[platform]=IOS&filter[state]=READY_FOR_REVIEW`);
  const submission =
    open.data[0] ??
    (
      await call(jwt, "POST", "/reviewSubmissions", {
        type: "reviewSubmissions",
        attributes: { platform: "IOS" },
        relationships: { app: { data: { type: "apps", id: app.id } } },
      })
    ).data;
  const items = await call(jwt, "GET", `/reviewSubmissions/${submission.id}/items`);
  if (!items.data.length) {
    await call(jwt, "POST", "/reviewSubmissionItems", {
      type: "reviewSubmissionItems",
      relationships: {
        reviewSubmission: { data: { type: "reviewSubmissions", id: submission.id } },
        appStoreVersion: { data: { type: "appStoreVersions", id: storeVersion.id } },
      },
    });
  }
  await call(jwt, "PATCH", `/reviewSubmissions/${submission.id}`, {
    type: "reviewSubmissions",
    id: submission.id,
    attributes: { submitted: true },
  });
  console.log(`Version ${version} submitted for App Review.`);
};

const [command, ...args] = process.argv.slice(2);
if (command !== "submit") fail("usage: app-store.mjs submit <version> <notes-dir> [--build N] [--submit] [--wait MIN]");
try {
  await submit(args[0], args[1], args.slice(2));
} catch (error) {
  fail(error.message);
}
