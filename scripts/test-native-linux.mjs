#!/usr/bin/env node
// Corre los tests nativos de C++ como la CI de Ubuntu (GCC, sin Bungee ni
// JUCE), dentro de WSL. En Windows pasan con MSVC y esconden fallos que solo
// salen en Linux: índices fuera de rango, #if sin Bungee, recuentos de
// asignaciones. Úsalo antes de etiquetar una versión.
//
//   npm run test:native:linux
//
// Necesita WSL con cmake y g++ (Ubuntu-24.04 por defecto; WSL_DISTRO la cambia).
// El build va a ~/lt-ci-tests dentro de WSL y se reutiliza entre ejecuciones.
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const distro = process.env.WSL_DISTRO ?? "Ubuntu-24.04";

function toWslPath(winPath) {
  const result = spawnSync("wsl", ["-d", distro, "--", "wslpath", "-a", winPath.replace(/\\/g, "/")], {
    encoding: "utf8",
  });
  if (result.status !== 0) {
    throw new Error(`No se pudo traducir la ruta a WSL (${distro}): ${result.stderr || result.stdout}`);
  }
  return result.stdout.trim();
}

if (process.platform !== "win32") {
  const direct = spawnSync(
    "bash",
    [
      "-c",
      `set -e; B="$HOME/lt-ci-tests"; cmake -S native/audio-engine-v2 -B "$B" -DLT_ENGINE_BUILD_TESTS=ON -DLT_ENGINE_USE_JUCE=OFF -DLT_ENGINE_USE_BUNGEE=OFF -DLT_ENGINE_USE_FFMPEG=OFF -DLT_ENGINE_USE_LIBSNDFILE=ON -DLT_ENGINE_USE_R8BRAIN=ON -DCMAKE_BUILD_TYPE=Debug; cmake --build "$B" --target lt_engine_tests --parallel; ctest --test-dir "$B" --output-on-failure`,
    ],
    { cwd: root, stdio: "inherit" },
  );
  process.exit(direct.status ?? 1);
}

const wslRoot = toWslPath(root);
const script = [
  "set -e",
  `cd "${wslRoot}"`,
  'B="$HOME/lt-ci-tests"',
  'cmake -S native/audio-engine-v2 -B "$B" -DLT_ENGINE_BUILD_TESTS=ON -DLT_ENGINE_USE_JUCE=OFF -DLT_ENGINE_USE_BUNGEE=OFF -DLT_ENGINE_USE_FFMPEG=OFF -DLT_ENGINE_USE_LIBSNDFILE=ON -DLT_ENGINE_USE_R8BRAIN=ON -DCMAKE_BUILD_TYPE=Debug',
  'cmake --build "$B" --target lt_engine_tests --parallel',
  'ctest --test-dir "$B" --output-on-failure',
].join("\n");

const run = spawnSync("wsl", ["-d", distro, "--", "bash", "-lc", script], { stdio: "inherit" });
process.exit(run.status ?? 1);
