import { spawnSync } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { BUNGEE_VERSION, ensureBungee, findBungeeDir } from "./fetch-bungee.mjs";

const allowedModes = new Set(["dev", "check", "build", "profile", "test"]);
const mode = process.argv[2] ?? "dev";

if (!allowedModes.has(mode)) {
  console.error(
    `Unsupported mode "${mode}". Use: dev | check | build | profile | test.`,
  );
  process.exit(1);
}

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");
const defaultTargetDir = path.join(repoRoot, "target-desktop-native");

const isTruthyEnvValue = (value) => /^(1|true|yes|on)$/i.test(value ?? "");

const detectToolchainFile = (rawEnv) => {
  if (rawEnv.CMAKE_TOOLCHAIN_FILE) {
    return rawEnv.CMAKE_TOOLCHAIN_FILE;
  }

  const candidates = [
    path.resolve(repoRoot, "..", "vcpkg", "scripts", "buildsystems", "vcpkg.cmake"),
    path.resolve(repoRoot, "vcpkg", "scripts", "buildsystems", "vcpkg.cmake"),
    "D:\\Repos\\vcpkg\\scripts\\buildsystems\\vcpkg.cmake",
  ];

  return candidates.find((candidate) => existsSync(candidate)) ?? "";
};

// Resolution (and, on a fresh clone, the one-time download) lives in
// fetch-bungee.mjs so the PowerShell launcher can reuse the same pinned
// version and the same candidate list.
const detectBungeeDir = (rawEnv) => findBungeeDir(rawEnv);

const detectAsioSdkDir = (rawEnv) => {
  // JUCE's ASIO device type needs iasiodrv.h from the Steinberg SDK at build
  // time. Public mirror: https://github.com/audiosdk/asio.git. The header
  // lives at <sdk>/common/iasiodrv.h; we use its presence as the validity
  // check, matching what dependencies.cmake expects.
  const candidates = [
    rawEnv.LT_ASIO_SDK_DIR,
    "D:/Repos/asiosdk",
    path.join(repoRoot, "vendor", "asiosdk"),
  ].filter(Boolean);

  return candidates.find((candidate) => existsSync(path.join(candidate, "common", "iasiodrv.h"))) ?? "";
};

const buildDesktopNativeEnv = (rawEnv) => {
  const env = {
    ...rawEnv,
    LIBRETRACKS_AUDIO_ENGINE: "cpp-v2",
    CARGO_TARGET_DIR: defaultTargetDir,
    LIBRETRACKS_AUDIO_DEBUG_LOG: rawEnv.LIBRETRACKS_AUDIO_DEBUG_LOG ?? path.join(repoRoot, "lt_audio_debug.log"),
    LIBRETRACKS_ENGINE_V2_BUNGEE: rawEnv.LIBRETRACKS_ENGINE_V2_BUNGEE ?? "1",
    LIBRETRACKS_ENGINE_V2_FFMPEG: rawEnv.LIBRETRACKS_ENGINE_V2_FFMPEG ?? (process.platform === "linux" ? "0" : "1"),
    VCPKG_DEFAULT_TRIPLET: rawEnv.VCPKG_DEFAULT_TRIPLET ?? "x64-windows-release",
  };

  const overlayTriplets = path.join(repoRoot, "native", "audio-engine-v2", "vcpkg-triplets");
  if (!env.VCPKG_OVERLAY_TRIPLETS && existsSync(overlayTriplets)) {
    env.VCPKG_OVERLAY_TRIPLETS = overlayTriplets;
  }

  const toolchainFile = detectToolchainFile(rawEnv);
  if (toolchainFile) {
    env.CMAKE_TOOLCHAIN_FILE = toolchainFile;
  }

  return env;
};

const run = (command, args, options = {}) => {
  const result = spawnSync(command, args, {
    stdio: "inherit",
    cwd: repoRoot,
    ...options,
  });

  if (result.error) {
    throw result.error;
  }

  if (typeof result.status === "number" && result.status !== 0) {
    process.exit(result.status);
  }
};

const ensureRemoteDist = () => {
  const remoteDist = path.join(repoRoot, "apps", "remote", "dist");
  if (!existsSync(remoteDist)) {
    run("npm", ["--prefix", "apps/remote", "run", "build"]);
  }
};

if (process.platform === "win32") {
  run("powershell", [
    "-ExecutionPolicy",
    "Bypass",
    "-File",
    ".\\scripts\\desktop-native.ps1",
    mode,
  ]);
  process.exit(0);
}

const env = {
  ...process.env,
};
const nativeEnv = buildDesktopNativeEnv(env);

const ensureEngineV2 = (normalizedEnv) => {
  const useBungeeRequested = isTruthyEnvValue(normalizedEnv.LIBRETRACKS_ENGINE_V2_BUNGEE) ? "ON" : "OFF";
  const useLibSndFile = "ON";
  const useR8Brain = "ON";
  const useFFmpeg = isTruthyEnvValue(normalizedEnv.LIBRETRACKS_ENGINE_V2_FFMPEG) ? "ON" : "OFF";
  const useE2ECapture = isTruthyEnvValue(normalizedEnv.LIBRETRACKS_ENGINE_E2E_CAPTURE) ? "ON" : "OFF";
  const bungeeDir = detectBungeeDir(normalizedEnv);
  const useBungee = useBungeeRequested === "ON" && bungeeDir ? "ON" : "OFF";
  const asioSdkDir = detectAsioSdkDir(normalizedEnv);
  const buildName = useBungeeRequested === "ON"
    ? (useFFmpeg === "ON" ? "build-bungee-on-ffmpeg" : "build-bungee-on")
    : (useFFmpeg === "ON" ? "build-bungee-off-ffmpeg" : "build-bungee-off");
  const resolvedBuildName = useE2ECapture === "ON" ? `${buildName}-e2e` : buildName;
  const buildDir = path.join(repoRoot, "native", "audio-engine-v2", resolvedBuildName);
  const buildArg = `native/audio-engine-v2/${resolvedBuildName}`;
  const buildConfig =
  mode === "build" || mode === "profile" || mode === "test"
    ? "Release"
    : "Debug";
  const libDir = process.platform === "win32" ? path.join(buildDir, buildConfig) : buildDir;

  console.log(`Audio Engine v2 Bungee requested: ${useBungeeRequested}`);
  console.log(`Audio Engine v2 Bungee: ${useBungee}`);
  if (bungeeDir) {
    console.log(`LT_BUNGEE_DIR: ${bungeeDir}`);
  }
  console.log(
    asioSdkDir
      ? `LT_ASIO_SDK_DIR: ${asioSdkDir}`
      : "LT_ASIO_SDK_DIR: (not set — ASIO module disabled)",
  );
  console.log(`VCPKG_DEFAULT_TRIPLET: ${normalizedEnv.VCPKG_DEFAULT_TRIPLET}`);
  if (normalizedEnv.CMAKE_TOOLCHAIN_FILE) {
    console.log(`CMAKE_TOOLCHAIN_FILE: ${normalizedEnv.CMAKE_TOOLCHAIN_FILE}`);
  }
  console.log(`Audio Engine v2 CMake build dir: ${buildDir}`);
  console.log(`Audio Engine v2 lib dir: ${libDir}`);
  console.log(`LT_ENGINE_USE_LIBSNDFILE: ${useLibSndFile}`);
  console.log(`LT_ENGINE_USE_R8BRAIN: ${useR8Brain}`);
  console.log(`LT_ENGINE_USE_FFMPEG: ${useFFmpeg}`);
  console.log(`LT_ENGINE_ENABLE_E2E_CAPTURE: ${useE2ECapture}`);

  if (isTruthyEnvValue(normalizedEnv.LIBRETRACKS_ENGINE_V2_CLEAN) && existsSync(buildDir)) {
    rmSync(buildDir, { recursive: true, force: true });
  }

  const configureArgs = [
    "-S",
    "native/audio-engine-v2",
    "-B",
    buildArg,
    "-DLT_ENGINE_BUILD_TESTS=OFF",
    "-DLT_ENGINE_BUILD_BENCHES=OFF",
    "-DLT_ENGINE_USE_JUCE=ON",
    `-DLT_ENGINE_USE_BUNGEE=${useBungee}`,
    `-DLT_ENGINE_USE_FFMPEG=${useFFmpeg}`,
    `-DLT_ENGINE_USE_LIBSNDFILE=${useLibSndFile}`,
    `-DLT_ENGINE_USE_R8BRAIN=${useR8Brain}`,
    `-DLT_ENGINE_ENABLE_E2E_CAPTURE=${useE2ECapture}`,
  ];
  // Visual Studio is multi-config and honours `--config` at build time.
  // Ninja/Unix Makefiles need CMAKE_BUILD_TYPE during configure or a nominal
  // "Release" build is actually left unoptimised.
  if (process.platform !== "win32") {
    configureArgs.push(`-DCMAKE_BUILD_TYPE=${buildConfig}`);
  }
  if (useBungee === "ON") {
    configureArgs.push(`-DLT_BUNGEE_DIR=${bungeeDir}`);
  }
  if (asioSdkDir) {
    configureArgs.push(`-DLT_ASIO_SDK_DIR=${asioSdkDir}`);
  }
  if (normalizedEnv.CMAKE_TOOLCHAIN_FILE) {
    configureArgs.push(`-DCMAKE_TOOLCHAIN_FILE=${normalizedEnv.CMAKE_TOOLCHAIN_FILE}`);
  }
  if (normalizedEnv.VCPKG_DEFAULT_TRIPLET) {
    configureArgs.push(`-DVCPKG_TARGET_TRIPLET=${normalizedEnv.VCPKG_DEFAULT_TRIPLET}`);
  }
  if (process.platform === "darwin") {
    configureArgs.push(`-DCMAKE_OSX_ARCHITECTURES=${normalizedEnv.CMAKE_OSX_ARCHITECTURES ?? "x86_64;arm64"}`);
    configureArgs.push(`-DCMAKE_OSX_DEPLOYMENT_TARGET=${normalizedEnv.MACOSX_DEPLOYMENT_TARGET ?? "12.0"}`);
  }

  // macOS + FFmpeg: build (or reuse) a minimal, decoder-only, LGPL, universal
  // FFmpeg from source and point pkg-config at it, so the engine links OUR
  // FFmpeg (LGPL, 10.15 floor) rather than a Homebrew GPL build whose dylibs
  // target a newer macOS and crash on Catalina/Big Sur. The bundle step then
  // relocates these into the .app like any other non-system dylib.
  if (process.platform === "darwin" && useFFmpeg === "ON") {
    const ffPrefix = path.join(repoRoot, "vendor", "ffmpeg-universal");
    run("bash", ["scripts/build-ffmpeg-universal.sh", ffPrefix]);
    const ffPkgconfig = path.join(ffPrefix, "lib", "pkgconfig");
    // run() inherits process.env, so set it there for the cmake configure below.
    process.env.PKG_CONFIG_PATH = [ffPkgconfig, process.env.PKG_CONFIG_PATH]
      .filter(Boolean)
      .join(":");
    console.log(`LGPL FFmpeg PKG_CONFIG_PATH: ${process.env.PKG_CONFIG_PATH}`);
  }

  run("cmake", configureArgs);
  run("cmake", [
    "--build",
    buildArg,
    "--config",
    buildConfig,
    "--target",
    "lt_audio_engine_v2",
  ]);

  const nativeVendorDir = path.join(repoRoot, "vendor", "bin", "native");
  mkdirSync(nativeVendorDir, { recursive: true });
  for (const fileName of readdirSync(nativeVendorDir)) {
    if (/\.(?:dll|dylib|so(?:\.\d+)*|framework)$/i.test(fileName)) {
      rmSync(path.join(nativeVendorDir, fileName), { recursive: true, force: true });
    }
  }
  for (const fileName of readdirSync(libDir)) {
    if (/\.(dll|dylib|so)$/i.test(fileName)) {
      copyFileSync(path.join(libDir, fileName), path.join(nativeVendorDir, fileName));
    } else if (/\.framework$/i.test(fileName)) {
      // macOS framework bundles (e.g. bungee.framework) are directories; mirror
      // them recursively so tauri.conf.json's bundle frameworks list resolves.
      cpSync(path.join(libDir, fileName), path.join(nativeVendorDir, fileName), { recursive: true });
    }
  }

  const vcpkgTriplet = normalizedEnv.VCPKG_DEFAULT_TRIPLET ?? "x64-windows-release";
  const buildVcpkgBin = path.join(buildDir, "vcpkg_installed", vcpkgTriplet, "bin");
  // Windows only: there FFmpeg comes from vcpkg as DLLs that must sit next to
  // the engine, so this copy is meaningless elsewhere. Linux gets its libav*
  // from our own LGPL prefix via PKG_CONFIG_PATH (scripts/build-ffmpeg-linux.sh)
  // and vendors them with scripts/linux-bundle-ffmpeg.sh; macOS relocates its
  // dylibs in the block below. Without this platform guard the vcpkg path is
  // checked on every OS and LT_ENGINE_USE_FFMPEG=ON simply cannot build outside
  // Windows — it throws before reaching the bundler.
  if (useFFmpeg === "ON" && process.platform === "win32") {
    if (!existsSync(buildVcpkgBin)) {
      throw new Error(`Expected FFmpeg runtime DLLs in ${buildVcpkgBin}, but the directory was not found.`);
    }
    for (const fileName of readdirSync(buildVcpkgBin)) {
      if (/\.dll$/i.test(fileName)) {
        copyFileSync(path.join(buildVcpkgBin, fileName), path.join(nativeVendorDir, fileName));
      }
    }
  }

  // macOS: the engine dylib links FFmpeg from the build machine's Homebrew
  // prefix by absolute path. Relocate those libav*.dylib into vendor/bin/native
  // with @rpath ids so the app is self-contained; otherwise dyld aborts at
  // launch on any Mac without that exact Homebrew install. No-op when FFmpeg is
  // off or no libav deps are present.
  if (process.platform === "darwin" && useFFmpeg === "ON") {
    run("bash", ["scripts/macos-bundle-ffmpeg.sh", nativeVendorDir]);
  }

  // macOS video output (docs/plans/completed/video-output, step 15): our own libmpv
  // next to the engine, like Windows does in desktop-native.ps1. Built once
  // (scripts/libmpv-macos.sh, slow the first time) and verified every time.
  if (process.platform === "darwin") {
    run("node", ["scripts/libmpv-fetch.mjs", "--into", nativeVendorDir]);

    // tauri.conf.json takes bundle.macOS.frameworks from this folder, which
    // release.yml fills on CI. Without it a fresh clone stops at
    // "Library not found: .../macos-frameworks/liblt_audio_engine_v2.dylib".
    const frameworksDir = path.join(repoRoot, "vendor", "bin", "macos-frameworks");
    rmSync(frameworksDir, { recursive: true, force: true });
    mkdirSync(frameworksDir, { recursive: true });
    for (const fileName of readdirSync(nativeVendorDir)) {
      if (/\.(?:dylib|framework)$/i.test(fileName)) {
        cpSync(path.join(nativeVendorDir, fileName), path.join(frameworksDir, fileName), {
          recursive: true,
          verbatimSymlinks: true,
        });
      }
    }
  }

  const pathSeparator = process.platform === "win32" ? ";" : ":";
  const vcpkgRoot = normalizedEnv.VCPKG_ROOT
    ?? (normalizedEnv.CMAKE_TOOLCHAIN_FILE
      ? path.resolve(path.dirname(normalizedEnv.CMAKE_TOOLCHAIN_FILE), "..", "..")
      : "");
  const triplet = normalizedEnv.VCPKG_DEFAULT_TRIPLET ?? "x64-windows-release";
  const vcpkgBin = vcpkgRoot ? path.join(vcpkgRoot, "installed", triplet, "bin") : "";
  const vcpkgDebugBin = vcpkgRoot ? path.join(vcpkgRoot, "installed", triplet, "debug", "bin") : "";
  const extraPath = [libDir, buildVcpkgBin, vcpkgDebugBin, vcpkgBin].filter((segment) => segment && existsSync(segment)).join(pathSeparator);
  return {
    ...normalizedEnv,
    LT_ENGINE_V2_LIB_DIR: libDir,
    PATH: `${extraPath}${pathSeparator}${normalizedEnv.PATH ?? ""}`,
  };
};

ensureRemoteDist();

// A missing SDK used to configure the engine with USE_BUNGEE=OFF, which builds
// fine and then plays warp/pitch as silence. Download it once instead, and
// stop if we cannot.
if (isTruthyEnvValue(nativeEnv.LIBRETRACKS_ENGINE_V2_BUNGEE) && !findBungeeDir(nativeEnv)) {
  try {
    nativeEnv.LT_BUNGEE_DIR = await ensureBungee(nativeEnv);
  } catch (error) {
    console.error(
      [
        "",
        `Could not obtain the Bungee SDK (${BUNGEE_VERSION}).`,
        `  ${error.message}`,
        "",
        "Without it warp and pitch shifting compile to silent no-op stubs.",
        "Unpack the SDK into vendor/bungee/, point LT_BUNGEE_DIR at one you",
        "already have, or build without it: LIBRETRACKS_ENGINE_V2_BUNGEE=0",
        "",
      ].join("\n"),
    );
    process.exit(1);
  }
}

const runEnv = ensureEngineV2(nativeEnv);

switch (mode) {
  case "dev":
    run(
      "npm",
      ["--prefix", "apps/desktop", "run", "tauri:dev"],
      { env: runEnv },
    );
    break;
  case "check":
    run(
      "cargo",
      ["check", "-p", "libretracks-desktop"],
      { env: runEnv },
    );
    break;
  case "build": {
    // The compatible speech workers (CPUs without AVX2) go into the bundle on
    // x86 Windows/Linux, as in release.yml.
    const tauriArgs = ["--prefix", "apps/desktop", "run", "tauri:build"];
    if (process.platform !== "darwin" && process.arch === "x64") {
      run("node", ["scripts/build-speech-worker.mjs"], { env: runEnv });
      tauriArgs.push("--", "--config", "src-tauri/tauri.speech-workers.conf.json");
    }
    run("npm", tauriArgs, { env: runEnv });
    break;
  }
  // Build de MEDICIÓN (docs/plans/completed/ui-performance/PROTOCOLO.md).
  //
  // `tauri build --debug` empaqueta el bundle de frontend de PRODUCCIÓN (sin
  // React en modo dev, sin Vite/HMR — los artefactos que ya invalidaron una
  // medición en este repo, ver docs/REDESIGN_transport_refs_to_stores.md) pero
  // deja el binario de Rust en debug. Eso importa por dos razones prácticas:
  //
  //   1. `is_debug_build()` es `cfg!(debug_assertions)`, y el PerfHud sólo se
  //      monta cuando es true. En un build de release el HUD NO existe.
  //   2. Tauri 2 sólo habilita DevTools en debug (la feature `devtools` no
  //      está activada en Cargo.toml), y sin consola no hay
  //      `window.__lt_perf.plan()` ni exportación.
  //
  // El engine C++ sí va en Release (arriba), así que el audio se comporta como
  // en producción. Lo único pesimista son los tiempos de IPC del lado Rust:
  // anótalo al comparar, y compara siempre profile contra profile.
  case "profile":
    run(
      "npm",
      ["--prefix", "apps/desktop", "run", "tauri:build", "--", "--debug"],
      { env: runEnv },
    );
    break;
  case "test": {
    // C++ DSP tests (doctest) FIRST — headless and deterministic (no audio
    // device), so they are the authoritative engine signal and gate the exit
    // code. A separate STATIC build with tests enabled.
    console.log("\n=== C++ engine DSP tests (ctest) ===");
    const cppTestBuildDir = "native/audio-engine-v2/build-tests";
    run("cmake", [
      "-S",
      "native/audio-engine-v2",
      "-B",
      cppTestBuildDir,
      "-DLT_ENGINE_BUILD_TESTS=ON",
      ...(runEnv.CMAKE_TOOLCHAIN_FILE
        ? [`-DCMAKE_TOOLCHAIN_FILE=${runEnv.CMAKE_TOOLCHAIN_FILE}`]
        : []),
    ], { env: runEnv });
    run("cmake", ["--build", cppTestBuildDir, "--config", "Release"], {
      env: runEnv,
    });
    run("ctest", ["--test-dir", cppTestBuildDir, "-C", "Release", "--output-on-failure"], {
      env: runEnv,
    });

    // Rust tests against the real engine. Many state.rs cases drive playback
    // and need an available audio device; on headless/CI machines they fail
    // with "Can't open the audio device!". Run for signal but do NOT gate the
    // exit code on them — the DSP suite above is authoritative.
    console.log(
      "\n=== Rust tests against the real engine (informational; needs audio device) ===",
    );
    const rustResult = spawnSync(
      "cargo",
      ["test", "-p", "libretracks-desktop", "-p", "lt-audio-engine-v2"],
      { stdio: "inherit", cwd: repoRoot, env: runEnv },
    );
    if (rustResult.status !== 0) {
      console.log(
        "Note: some real-engine Rust tests failed (often \"Can't open the audio device!\"). Not gating exit code on them.",
      );
    }
    break;
  }
}
