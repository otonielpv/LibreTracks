#!/usr/bin/env node
// Builds the compatible speech workers (crates/libretracks-speech, binary
// lt-speech-worker) for CPUs without AVX2 (Pentium/Celeron, pre-Haswell
// Intel, pre-2015 AMD), where the fast build inside the app would crash:
// - lt-speech-worker-avx: AVX only (Sandy/Ivy Bridge, AMD FX);
// - lt-speech-worker: no x86 extension at all (plain SSE2, any x86-64).
// Tauri ships both next to the app (bundle.externalBin in
// tauri.speech-workers.conf.json).
//
// Usage: node scripts/build-speech-worker.mjs [--debug]
//
// Run by release.yml (Windows and Linux) and by `npm run build:desktop:native`
// on x64. NOTE: the root .gitignore's `build*` swallows this file by name; it
// is kept in git by an explicit `!scripts/build-speech-worker.mjs`.

import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const debug = process.argv.includes("--debug");
const profile = debug ? "debug" : "release";

// One short target dir per variant (Windows MAX_PATH bites CMake inside
// whisper-rs-sys otherwise). whisper-rs-sys does not rebuild when GGML_*
// change, so a shared one would mix the builds.
const ALL_X86 = [
  "GGML_NATIVE",
  "GGML_AVX",
  "GGML_AVX2",
  "GGML_AVX_VNNI",
  "GGML_AVX512",
  "GGML_FMA",
  "GGML_F16C",
  "GGML_BMI2",
  "GGML_SSE42",
];
const off = Object.fromEntries(ALL_X86.map((flag) => [flag, "OFF"]));
const VARIANTS = [
  { name: "lt-speech-worker-avx", feature: "compat-avx", targetDir: "target-speech-avx", ggml: { ...off, GGML_AVX: "ON", GGML_SSE42: "ON" } },
  { name: "lt-speech-worker", feature: "compat", targetDir: "target-speech-sse2", ggml: off },
];

const host = spawnSync("rustc", ["-vV"], { encoding: "utf8" });
if (host.status !== 0) {
  console.error("[speech-worker] rustc -vV failed");
  process.exit(1);
}
const triple = /^host:\s*(\S+)/m.exec(host.stdout)?.[1];
if (!triple) {
  console.error("[speech-worker] could not read the host triple from rustc -vV");
  process.exit(1);
}

const exe = process.platform === "win32" ? ".exe" : "";
// Tauri's externalBin wants the target triple in the source name and installs
// it without it, next to the app.
const binDir = path.join(repoRoot, "apps", "desktop", "src-tauri", "binaries");
mkdirSync(binDir, { recursive: true });

for (const variant of VARIANTS) {
  const targetDir = path.join(repoRoot, variant.targetDir);
  const args = ["build", "-p", "libretracks-speech", "--bin", "lt-speech-worker", "--features", variant.feature];
  if (!debug) args.push("--release");
  console.log(`[speech-worker] ${variant.name}: cargo ${args.join(" ")}`);
  const build = spawnSync("cargo", args, {
    cwd: repoRoot,
    stdio: "inherit",
    shell: process.platform === "win32",
    env: { ...process.env, ...variant.ggml, CARGO_TARGET_DIR: targetDir },
  });
  if (build.status !== 0) process.exit(build.status ?? 1);
  const shipped = path.join(binDir, `${variant.name}-${triple}${exe}`);
  copyFileSync(path.join(targetDir, profile, `lt-speech-worker${exe}`), shipped);
  console.log(`[speech-worker] ${shipped}`);
}
