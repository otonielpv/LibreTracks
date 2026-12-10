import { create } from "zustand";

import type { McpActivity, McpStatus } from "./mcpApi";

/** Rows kept in the panel, newest first. The server keeps its own 500. */
export const MCP_ACTIVITY_CAP = 200;

export type McpToast = { id: number; tool: string; summary: string };

type McpStoreState = {
  status: McpStatus | null;
  activity: McpActivity[];
  toast: McpToast | null;
  setStatus: (status: McpStatus) => void;
  setActivity: (rows: McpActivity[]) => void;
  pushActivity: (row: McpActivity) => void;
  clearActivity: () => void;
  showToast: (toast: McpToast) => void;
  clearToast: () => void;
};

export const INITIAL_MCP_STATE = {
  status: null,
  activity: [],
  toast: null,
} satisfies Partial<McpStoreState>;

export const useMcpStore = create<McpStoreState>((set) => ({
  ...INITIAL_MCP_STATE,
  setStatus: (status) => set({ status }),
  setActivity: (rows) => set({ activity: rows.slice(0, MCP_ACTIVITY_CAP) }),
  pushActivity: (row) => set((state) => ({ activity: [row, ...state.activity].slice(0, MCP_ACTIVITY_CAP) })),
  clearActivity: () => set({ activity: [] }),
  showToast: (toast) => set({ toast }),
  clearToast: () => set({ toast: null }),
}));

/** The pause pill shows whenever the server is on. */
export function selectAssistantOn(state: McpStoreState): boolean {
  return Boolean(state.status?.enabled && state.status.running);
}

export function selectPaused(state: McpStoreState): boolean {
  return Boolean(state.status?.paused);
}
