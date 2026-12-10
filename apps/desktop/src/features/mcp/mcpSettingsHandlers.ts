import { MCP_TOOL_SETS, type McpApi, type McpRole, type McpStatus } from "./mcpApi";
import { buildSnippet, type McpSnippetKind } from "./mcpSnippets";

export type McpHandlerDeps = {
  api: McpApi;
  setStatus: (status: McpStatus) => void;
  setActivity: (rows: Awaited<ReturnType<McpApi["activity"]>>) => void;
  clearActivity: () => void;
  getStatus: () => McpStatus | null;
  writeClipboard: (text: string) => Promise<void>;
  onError: (message: string) => void;
  onCopied: (what: "url" | "token" | McpSnippetKind) => void;
};

/**
 * What the Assistant settings panel does, apart from drawing it (the pattern
 * of `create*Handlers`: dependencies in, one instance with `useMemo`).
 */
export function createMcpSettingsHandlers(deps: McpHandlerDeps) {
  const guard = async (work: () => Promise<void>) => {
    try {
      await work();
    } catch (error) {
      deps.onError(error instanceof Error ? error.message : String(error));
    }
  };
  const apply = (next: Promise<McpStatus>) => next.then(deps.setStatus);

  return {
    refresh: () =>
      guard(async () => {
        deps.setStatus(await deps.api.status());
        deps.setActivity(await deps.api.activity());
      }),
    setEnabled: (enabled: boolean) => guard(() => apply(deps.api.setEnabled(enabled))),
    setRole: (role: McpRole) => guard(() => apply(deps.api.setRole(role))),
    setAllowEditPlaying: (allow: boolean) => guard(() => apply(deps.api.setAllowEditPlaying(allow))),
    setPaused: (paused: boolean) => guard(() => apply(deps.api.pause(paused))),

    /** A set is seen unless it is in the disabled list. */
    setSetEnabled: (name: string, enabled: boolean) =>
      guard(async () => {
        const disabled = new Set(deps.getStatus()?.disabledSets ?? []);
        if (enabled) disabled.delete(name);
        else disabled.add(name);
        const ordered = MCP_TOOL_SETS.filter((set) => disabled.has(set));
        await apply(deps.api.setToolSets(ordered));
      }),

    addRoot: (path: string) =>
      guard(async () => {
        const clean = path.trim();
        if (!clean) return;
        const current = deps.getStatus()?.extraRoots ?? [];
        if (current.includes(clean)) return;
        await apply(deps.api.setExtraRoots([...current, clean]));
      }),
    removeRoot: (path: string) =>
      guard(async () => {
        const current = deps.getStatus()?.extraRoots ?? [];
        await apply(deps.api.setExtraRoots(current.filter((root) => root !== path)));
      }),

    copyUrl: () =>
      guard(async () => {
        const url = deps.getStatus()?.url;
        if (!url) return;
        await deps.writeClipboard(url);
        deps.onCopied("url");
      }),
    /** The token is asked for now, so a regenerated one is always the one copied. */
    copyToken: () =>
      guard(async () => {
        await deps.writeClipboard(await deps.api.token());
        deps.onCopied("token");
      }),
    copySnippet: (kind: McpSnippetKind) =>
      guard(async () => {
        const url = deps.getStatus()?.url;
        if (!url) return;
        await deps.writeClipboard(buildSnippet(kind, url, await deps.api.token()));
        deps.onCopied(kind);
      }),
    /** Disconnects whoever is connected: the caller asks first. */
    regenerateToken: () =>
      guard(async () => {
        await deps.api.regenerateToken();
      }),

    clearActivity: () =>
      guard(async () => {
        await deps.api.clearActivity();
        deps.clearActivity();
      }),
  };
}

export type McpSettingsHandlers = ReturnType<typeof createMcpSettingsHandlers>;
