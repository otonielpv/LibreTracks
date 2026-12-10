/**
 * Ready-to-paste configuration for the AI clients. Pure: the token is given
 * in only when the user copies; on screen it is always the placeholder.
 */

export const TOKEN_PLACEHOLDER = "<token>";

export type McpSnippetKind = "claudeCode" | "json" | "claudeDesktop" | "codex";

export function claudeCodeCommand(url: string, token: string): string {
  return `claude mcp add --transport http libretracks ${url} --header "Authorization: Bearer ${token}"`;
}

export function jsonConfig(url: string, token: string): string {
  return JSON.stringify(
    { mcpServers: { libretracks: { url, headers: { Authorization: `Bearer ${token}` } } } },
    null,
    2,
  );
}

/** The stdio bridge installed next to the app reads port and token itself. */
export const BRIDGE_PATH_PLACEHOLDER = "<LibreTracks folder>/libretracks-mcp-bridge";

export function claudeDesktopConfig(): string {
  return JSON.stringify({ mcpServers: { libretracks: { command: BRIDGE_PATH_PLACEHOLDER } } }, null, 2);
}

/** Codex reads the token from an environment variable, so none is written here. */
export const CODEX_TOKEN_ENV = "LIBRETRACKS_MCP_TOKEN";

export function codexConfig(url: string): string {
  return `[mcp_servers.libretracks]\nurl = "${url}"\nbearer_token_env_var = "${CODEX_TOKEN_ENV}"`;
}

export function buildSnippet(kind: McpSnippetKind, url: string, token: string): string {
  if (kind === "claudeDesktop") return claudeDesktopConfig();
  if (kind === "codex") return codexConfig(url);
  return kind === "claudeCode" ? claudeCodeCommand(url, token) : jsonConfig(url, token);
}
