// Builds libretracks-mcp-bridge (stdio to HTTP bridge for AI clients) and puts
// it in vendor/bin/native, which the Tauri bundle copies next to the app.
// macOS: universal binary (lipo of arm64 and x86_64).
// Usage: node scripts/build-mcp-bridge.mjs
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const exe = process.platform === "win32" ? ".exe" : "";
const name = `libretracks-mcp-bridge${exe}`;
const out = join(root, "vendor", "bin", "native");
mkdirSync(out, { recursive: true });

function run(cmd, args) {
  const r = spawnSync(cmd, args, { cwd: root, stdio: "inherit", shell: false });
  if (r.status !== 0) process.exit(r.status ?? 1);
}
// The workspace may redirect the target dir (.cargo/config): ask cargo.
const meta = spawnSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });
const targetDir = meta.status === 0 ? JSON.parse(meta.stdout).target_directory : join(root, "target");

if (process.platform === "darwin") {
  const targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
  for (const t of targets) run("cargo", ["build", "--release", "-p", "libretracks-mcp-bridge", "--target", t]);
  run("lipo", ["-create", ...targets.map((t) => join(targetDir, t, "release", name)), "-output", join(out, name)]);
} else {
  run("cargo", ["build", "--release", "-p", "libretracks-mcp-bridge"]);
  copyFileSync(join(targetDir, "release", name), join(out, name));
}
console.log(`bridge -> ${join(out, name)}`);
