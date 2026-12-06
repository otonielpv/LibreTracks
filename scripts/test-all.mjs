#!/usr/bin/env node
// Cross-platform orchestrator for the full LibreTracks test suite.
//
// Runs each suite sequentially, prints a clear per-suite banner, and exits
// non-zero if any suite fails (after running them all, so you see every
// failure in one pass instead of stopping at the first).
//
// El motor de audio nativo compilado (C/C++) NO se ejecuta aqui: eso es
// `npm run test:native`. El crate de escritorio si, con la feature `no-link`,
// que cambia el FFI por stubs y no necesita ni el motor ni vcpkg.

import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const __dirname = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(__dirname, "..");

const isWindows = process.platform === "win32";
const npmCmd = isWindows ? "npm.cmd" : "npm";

/**
 * @typedef {{ name: string, cmd: string, args: string[] }} Suite
 */

/** @type {Suite[]} */
const suites = [
  {
    name: "shared (vitest)",
    cmd: npmCmd,
    args: ["--prefix", "packages/shared", "run", "test"],
  },
  {
    name: "desktop frontend (vitest)",
    cmd: npmCmd,
    args: ["--prefix", "apps/desktop", "run", "test"],
  },
  {
    name: "remote frontend (vitest)",
    cmd: npmCmd,
    args: ["--prefix", "apps/remote", "run", "test"],
  },
  {
    name: "rust crates (cargo)",
    cmd: "cargo",
    args: [
      "test",
      "-p",
      "libretracks-core",
      "-p",
      "libretracks-project",
      "-p",
      "libretracks-audio",
      "-p",
      "libretracks-remote",
      "-p",
      "libretracks-link",
      "-p",
      "libretracks-analysis",
      "-p",
      "libretracks-speech",
    ],
  },
  {
    // `--lib` a proposito: el arnes del binario enlaza el recurso de manifest
    // de tauri_build y chocaria con el que build.rs le pone al de la lib
    // (ver embed_common_controls_manifest_in_tests en src-tauri/build.rs).
    name: "desktop crate (cargo, no-link)",
    cmd: "cargo",
    args: [
      "test",
      "--lib",
      "-p",
      "libretracks-desktop",
      "--features",
      "libretracks-desktop/no-link",
    ],
  },
  {
    // Herramienta de los bancos del motor, no producto — pero un test que nadie
    // ejecuta se pudre, y estos son los que impiden que un analizador roto
    // publique medidas que parecen buenas. Node puro, sin nativo ni vcpkg:
    // cuestan alrededor de un segundo.
    name: "audio bench tooling (node:test)",
    // "node" del PATH, no process.execPath: runSuite lanza con shell en
    // Windows y ahi una ruta con espacios ("C:\\Program Files\\nodejs\\...")
    // se parte en el espacio. Las demas suites ya dependen del PATH igual.
    cmd: "node",
    args: [
      "--test",
      "scripts/audio-perf/audio-fidelity-analysis.test.mjs",
      "scripts/audio-perf/audio-prepared-cache.test.mjs",
      "scripts/audio-perf/audio-wav.test.mjs",
    ],
  },
];

/**
 * @param {Suite} suite
 * @returns {Promise<number>}
 */
function runSuite(suite) {
  return new Promise((resolvePromise) => {
    const banner = `\n${"=".repeat(60)}\n  ${suite.name}\n${"=".repeat(60)}`;
    console.log(banner);

    const child = spawn(suite.cmd, suite.args, {
      cwd: repoRoot,
      stdio: "inherit",
      shell: isWindows, // resolve npm.cmd / cargo on Windows PATH
    });

    child.on("close", (code) => resolvePromise(code ?? 1));
    child.on("error", (err) => {
      console.error(`Failed to start "${suite.name}": ${err.message}`);
      resolvePromise(1);
    });
  });
}

const results = [];
for (const suite of suites) {
  const code = await runSuite(suite);
  results.push({ name: suite.name, code });
}

console.log(`\n${"=".repeat(60)}\n  SUMMARY\n${"=".repeat(60)}`);
let failed = false;
for (const { name, code } of results) {
  const status = code === 0 ? "PASS" : `FAIL (exit ${code})`;
  console.log(`  ${code === 0 ? "✓" : "✗"} ${name.padEnd(32)} ${status}`);
  if (code !== 0) failed = true;
}
console.log("");

process.exit(failed ? 1 : 0);
