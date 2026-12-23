import { runChartOp, type ChartOpInput } from "@libretracks/shared/charts/mcpChartOps";

import { sessionPackageFileName, songPackageFileName } from "../transport/cloud/exportWiring";
import { getSong } from "../transport/songStore";

/**
 * The lyrics and chords operations the assistant asks the app for. Rust
 * emits `mcp:chart-op` with a request id; the chart logic (one ChordPro
 * parser, one section vocabulary) runs here and the answer goes back through
 * `mcp_chart_reply`. Rust then saves the result with the editor's own
 * command, so nothing is written from here.
 */

export type ChartOpRequest = { id: string; op: string; input: ChartOpInput };

export type ChartOpReply = { id: string; ok: boolean; value?: unknown; error?: string };

/** What each operation computes. Uploads are named like the app names them. */
function runOp({ op, input }: ChartOpRequest): unknown {
  if (op !== "package_name") return runChartOp(op, input);
  const song = getSong();
  if (song && input.regionId == null) return { fileName: sessionPackageFileName(song) };
  const regionId = String(input.regionId);
  if (!song?.regions.some((region) => region.id === regionId)) {
    throw new Error("The app is still loading the session. Try again in a moment.");
  }
  return { fileName: songPackageFileName(song, regionId) };
}

/** Compute the answer to one request; never throws. */
export function answerChartOp(request: ChartOpRequest): ChartOpReply {
  try {
    return { id: request.id, ok: true, value: runOp(request) };
  } catch (error) {
    return { id: request.id, ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}

/** Start answering; returns the function that stops it. */
export async function startMcpChartBridge(): Promise<() => void> {
  const { listen } = await import("@tauri-apps/api/event");
  const { invoke } = await import("@tauri-apps/api/core");
  return listen<ChartOpRequest>("mcp:chart-op", (event) => {
    const reply = answerChartOp(event.payload);
    void invoke("mcp_chart_reply", { ...reply });
  });
}
