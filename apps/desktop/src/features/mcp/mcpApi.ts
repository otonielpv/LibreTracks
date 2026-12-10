/**
 * The assistant (MCP server) commands and events of the desktop app (plan
 * mcp-server, step 10). The access token is never part of the status or the
 * settings: it is asked for only when the user copies it.
 */
import { invokeCommand } from "@libretracks/shared/desktopApi";

export type McpRole = "viewer" | "controller" | "editor";

/** The tool sets the user can switch off, in the order the panel lists them. */
export const MCP_TOOL_SETS = ["read", "repertoire", "structure", "mix", "lyrics", "cues", "transport"] as const;

export type McpStatus = {
  enabled: boolean;
  running: boolean;
  port: number | null;
  role: McpRole;
  paused: boolean;
  allowEditWhilePlaying: boolean;
  toolSets: string[];
  disabledSets: string[];
  extraRoots: string[];
  url: string | null;
};

export type McpActivity = {
  atMs: number;
  tool: string;
  summary: string;
  ok: boolean;
  message: string | null;
  durationMs: number;
  /** An editing tool: the app warns about these. */
  edit: boolean;
};

export const MCP_ACTIVITY_EVENT = "mcp:activity";

export const mcpApi = {
  status: () => invokeCommand<McpStatus>("mcp_status"),
  setEnabled: (enabled: boolean) => invokeCommand<McpStatus>("mcp_set_enabled", { enabled }),
  setRole: (role: McpRole) => invokeCommand<McpStatus>("mcp_set_role", { role }),
  setAllowEditPlaying: (allow: boolean) => invokeCommand<McpStatus>("mcp_set_allow_edit_playing", { allow }),
  setToolSets: (disabled: string[]) => invokeCommand<McpStatus>("mcp_set_tool_sets", { disabled }),
  setExtraRoots: (roots: string[]) => invokeCommand<McpStatus>("mcp_set_extra_roots", { roots }),
  pause: (paused: boolean) => invokeCommand<McpStatus>("mcp_pause", { paused }),
  token: () => invokeCommand<string>("mcp_token"),
  regenerateToken: () => invokeCommand<string>("mcp_regenerate_token"),
  activity: (limit = 200) => invokeCommand<McpActivity[]>("mcp_activity_log", { limit }),
  clearActivity: () => invokeCommand<void>("mcp_clear_activity"),
  undo: () => invokeCommand<unknown>("undo_action"),
};

export type McpApi = typeof mcpApi;

export async function listenToMcpActivity(handler: (entry: McpActivity) => void) {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<McpActivity>(MCP_ACTIVITY_EVENT, (message) => handler(message.payload));
}
