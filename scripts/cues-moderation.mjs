#!/usr/bin/env node
// Moderación de la biblioteca comunitaria de cues.
//   CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs list [--status suspended|reported|pending|published|removed]
//   CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs restore <id>
//   CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs remove <id>
//   CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs approve <id>
//   CUES_ADMIN_TOKEN=... node scripts/cues-moderation.mjs prequeue on|off
// CUES_BASE_URL cambia el servidor (por defecto https://libretracks.com).
const base = process.env.CUES_BASE_URL ?? "https://libretracks.com";
const token = process.env.CUES_ADMIN_TOKEN;
const [command, ...args] = process.argv.slice(2);

if (!token) {
  console.error("Falta CUES_ADMIN_TOKEN en el entorno.");
  process.exit(2);
}
const headers = { Authorization: `Bearer ${token}`, "Content-Type": "application/json" };
const call = async (path, init) => {
  const response = await fetch(`${base}/api/cues/admin${path}`, { headers, ...init });
  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    console.error(`Error ${response.status}: ${body.message ?? body.error ?? "desconocido"}`);
    process.exit(1);
  }
  return body;
};
const act = (body) => call("", { method: "POST", body: JSON.stringify(body) });

if (command === "list") {
  const status = args[0] === "--status" ? args[1] : "suspended";
  const { packs, prequeue } = await call(`?status=${encodeURIComponent(status)}`);
  console.log(`Aprobación previa: ${prequeue ? "ON" : "off"}. ${packs.length} pack(s) en «${status}».`);
  for (const pack of packs) {
    console.log(`${pack.id}  ${pack.status.padEnd(9)} denuncias=${pack.reports}  ${pack.name} (${pack.author}, ${pack.license})`);
  }
} else if (["restore", "remove", "approve"].includes(command) && args[0]) {
  console.log(await act({ action: command, id: args[0] }));
} else if (command === "prequeue" && ["on", "off"].includes(args[0])) {
  console.log(await act({ action: "prequeue", value: args[0] }));
} else {
  console.error("Uso: list [--status X] | restore <id> | remove <id> | approve <id> | prequeue on|off");
  process.exit(2);
}
