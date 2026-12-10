import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@libretracks/shared/desktopApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@libretracks/shared/desktopApi")>();
  return { ...actual, isTauriApp: true, isMobileApp: false };
});

const api = vi.hoisted(() => ({
  status: vi.fn(),
  setEnabled: vi.fn(),
  setRole: vi.fn(),
  setAllowEditPlaying: vi.fn(),
  setToolSets: vi.fn(),
  setExtraRoots: vi.fn(),
  pause: vi.fn(),
  token: vi.fn(async () => "tok-1"),
  regenerateToken: vi.fn(async () => "tok-2"),
  activity: vi.fn(async (): Promise<unknown[]> => []),
  clearActivity: vi.fn(async () => undefined),
  undo: vi.fn(async () => undefined),
}));
const listeners = vi.hoisted(() => ({ activity: null as null | ((entry: unknown) => void) }));

vi.mock("./mcpApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./mcpApi")>();
  return {
    ...actual,
    mcpApi: api,
    listenToMcpActivity: vi.fn(async (handler: (entry: unknown) => void) => {
      listeners.activity = handler;
      return () => {
        listeners.activity = null;
      };
    }),
  };
});

import i18n from "../../shared/i18n";
import { allSettingsTabs, MOBILE_HIDDEN_SETTINGS_TABS, visibleSettingsTabs } from "../transport/settings/visibleSettingsTabs";
import { GUEST_HIDDEN_SETTINGS_TABS } from "../transport/panels/SettingsPanel";
import type { McpActivity, McpStatus } from "./mcpApi";
import { McpRoot } from "./McpRoot";
import { createMcpSettingsHandlers } from "./mcpSettingsHandlers";
import { McpSettingsTab } from "./McpSettingsTab";
import { buildSnippet } from "./mcpSnippets";
import { INITIAL_MCP_STATE, MCP_ACTIVITY_CAP, useMcpStore } from "./mcpStore";

function status(patch: Partial<McpStatus> = {}): McpStatus {
  return {
    enabled: true,
    running: true,
    port: 3040,
    role: "editor",
    paused: false,
    allowEditWhilePlaying: false,
    toolSets: ["read", "repertoire", "structure", "mix", "lyrics", "cues", "transport"],
    disabledSets: ["transport"],
    extraRoots: [],
    url: "http://127.0.0.1:3040/mcp",
    ...patch,
  };
}

function row(i: number, patch: Partial<McpActivity> = {}): McpActivity {
  return { atMs: 1_000 + i, tool: `tool_${i}`, summary: `{"n":${i}}`, ok: true, message: null, durationMs: 3, edit: false, ...patch };
}

const written: string[] = [];

beforeAll(async () => {
  await i18n.changeLanguage("en");
});

beforeEach(() => {
  written.length = 0;
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn(async (text: string) => void written.push(text)) },
  });
  api.status.mockImplementation(async () => useMcpStore.getState().status ?? status());
  api.activity.mockImplementation(async () => useMcpStore.getState().activity);
  api.setEnabled.mockImplementation(async (enabled: boolean) => status({ enabled, running: enabled }));
  api.pause.mockImplementation(async (paused: boolean) => status({ paused }));
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  useMcpStore.setState(INITIAL_MCP_STATE);
});

describe("the assistant panel at each size", () => {
  it.each([
    ["wide", 12],
    ["medium", 8],
    ["short", 4],
  ] as const)("%s shows at most %i log rows and keeps its layout", async (layout, rows) => {
    useMcpStore.setState({ status: status(), activity: Array.from({ length: 30 }, (_, i) => row(i)) });
    render(<McpSettingsTab layoutClass={layout} />);
    const panel = await screen.findByRole("tabpanel");
    expect(panel.getAttribute("data-layout")).toBe(layout);
    expect(screen.getByLabelText("Activity").querySelectorAll("li")).toHaveLength(rows);
    // The long introduction goes away when the window is short.
    expect(Boolean(panel.querySelector(".lt-mcp-intro"))).toBe(layout !== "short");
  });
});

describe("token", () => {
  it("is never shown or offered while the server is off", async () => {
    useMcpStore.setState({ status: status({ enabled: false, running: false, url: null }) });
    render(<McpSettingsTab layoutClass="wide" />);
    expect(await screen.findByLabelText("Enable the AI assistant")).toBeTruthy();
    expect(screen.queryByText("Copy token")).toBeNull();
    expect(screen.queryByText("<token>")).toBeNull();
  });

  it("copies the real value on demand and never shows it", async () => {
    useMcpStore.setState({ status: status() });
    render(<McpSettingsTab layoutClass="wide" />);
    fireEvent.click(await screen.findByText("Copy token"));
    await waitFor(() => expect(written).toEqual(["tok-1"]));
    expect(document.body.textContent).not.toContain("tok-1");
    fireEvent.click(screen.getAllByText("Copy")[0]);
    await waitFor(() => expect(written[1]).toContain("Bearer tok-1"));
    expect(written[1]).toContain("claude mcp add");
  });

  it("asks before regenerating and the next copy gives the new one", async () => {
    useMcpStore.setState({ status: status() });
    render(<McpSettingsTab layoutClass="wide" />);
    fireEvent.click(await screen.findByText("Regenerate token"));
    // Asked first: nothing happened yet.
    expect(api.regenerateToken).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Cancel"));
    expect(api.regenerateToken).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Regenerate token"));
    api.token.mockResolvedValueOnce("tok-2");
    fireEvent.click(screen.getByText("Regenerate"));
    await waitFor(() => expect(api.regenerateToken).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByText("Copy token"));
    await waitFor(() => expect(written).toEqual(["tok-2"]));
  });

  it("builds both snippets with the address and the token", () => {
    expect(buildSnippet("claudeCode", "http://127.0.0.1:3040/mcp", "abc")).toBe(
      'claude mcp add --transport http libretracks http://127.0.0.1:3040/mcp --header "Authorization: Bearer abc"',
    );
    const json = JSON.parse(buildSnippet("json", "http://127.0.0.1:3040/mcp", "abc"));
    expect(json.mcpServers.libretracks.headers.Authorization).toBe("Bearer abc");
  });
});

describe("activity log", () => {
  it("receives new rows live, filters and respects the cap", async () => {
    useMcpStore.setState({ status: status(), activity: [row(1, { tool: "create_song" })] });
    render(<McpSettingsTab layoutClass="wide" />);
    expect(await screen.findByText("create_song")).toBeTruthy();
    act(() => useMcpStore.getState().pushActivity(row(2, { tool: "set_tempo" })));
    expect(screen.getByText("set_tempo")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Filter"), { target: { value: "create" } });
    expect(screen.queryByText("set_tempo")).toBeNull();
    expect(screen.getByText("create_song")).toBeTruthy();

    for (let i = 0; i < MCP_ACTIVITY_CAP + 50; i += 1) useMcpStore.getState().pushActivity(row(i + 10));
    expect(useMcpStore.getState().activity).toHaveLength(MCP_ACTIVITY_CAP);
    expect(useMcpStore.getState().activity[0].tool).toBe(`tool_${MCP_ACTIVITY_CAP + 49 + 10}`);
  });

  it("clears the server log and the panel together", async () => {
    useMcpStore.setState({ status: status(), activity: [row(1)] });
    render(<McpSettingsTab layoutClass="wide" />);
    fireEvent.click(await screen.findByText("Clear"));
    await waitFor(() => expect(useMcpStore.getState().activity).toEqual([]));
    expect(api.clearActivity).toHaveBeenCalled();
  });
});

describe("pause AI", () => {
  it("shows the pill whenever the server is on and pauses and resumes", async () => {
    useMcpStore.setState({ status: status() });
    render(<McpRoot />);
    const pill = await screen.findByText("Pause AI");
    fireEvent.click(pill);
    await waitFor(() => expect(api.pause).toHaveBeenCalledWith(true));
    expect(await screen.findByText("Resume AI")).toBeTruthy();
    expect(useMcpStore.getState().status?.paused).toBe(true);
  });

  it("is not there with the server off", async () => {
    useMcpStore.setState({ status: status({ enabled: false, running: false }) });
    render(<McpRoot />);
    await waitFor(() => expect(api.status).toHaveBeenCalled());
    expect(screen.queryByText("Pause AI")).toBeNull();
  });

  it("warns about a change with a one-click undo", async () => {
    useMcpStore.setState({ status: status() });
    render(<McpRoot />);
    await waitFor(() => expect(listeners.activity).not.toBeNull());
    act(() => listeners.activity?.(row(1, { tool: "set_tempo", edit: true })));
    expect(await screen.findByText("AI changed the session (set_tempo)")).toBeTruthy();
    fireEvent.click(screen.getByText("Undo"));
    expect(api.undo).toHaveBeenCalled();
    expect(screen.queryByText("Undo")).toBeNull();
    // A read is not announced.
    act(() => listeners.activity?.(row(2, { tool: "get_song", edit: false })));
    expect(screen.queryByText(/AI changed the session/)).toBeNull();
  });
});

describe("handlers", () => {
  function handlersWith(current: McpStatus) {
    let latest = current;
    const handlers = createMcpSettingsHandlers({
      api: api as never,
      setStatus: (next) => {
        latest = next;
      },
      setActivity: () => undefined,
      clearActivity: () => undefined,
      getStatus: () => latest,
      writeClipboard: async () => undefined,
      onError: () => undefined,
      onCopied: () => undefined,
    });
    return handlers;
  }

  it("turns a set on or off by editing the disabled list in order", async () => {
    api.setToolSets.mockImplementation(async (disabled: string[]) => status({ disabledSets: disabled }));
    const handlers = handlersWith(status({ disabledSets: ["transport"] }));
    await handlers.setSetEnabled("cues", false);
    expect(api.setToolSets).toHaveBeenLastCalledWith(["cues", "transport"]);
    await handlers.setSetEnabled("transport", true);
    expect(api.setToolSets).toHaveBeenLastCalledWith(["cues"]);
    await handlers.setSetEnabled("cues", true);
    expect(api.setToolSets).toHaveBeenLastCalledWith([]);
  });

  it("adds a folder once and removes it", async () => {
    api.setExtraRoots.mockImplementation(async (roots: string[]) => status({ extraRoots: roots }));
    const handlers = handlersWith(status({ extraRoots: ["D:/Audio"] }));
    await handlers.addRoot("D:/Audio");
    expect(api.setExtraRoots).not.toHaveBeenCalled();
    await handlers.addRoot("  E:/Packs ");
    expect(api.setExtraRoots).toHaveBeenLastCalledWith(["D:/Audio", "E:/Packs"]);
    await handlers.removeRoot("D:/Audio");
    expect(api.setExtraRoots).toHaveBeenLastCalledWith(["E:/Packs"]);
  });
});

describe("where the panel exists", () => {
  it("is a desktop tab: hidden on phones and for network guests", () => {
    const t = i18n.t.bind(i18n);
    const ids = allSettingsTabs(t).map((tab) => tab.id);
    expect(ids).toContain("mcp");
    expect(MOBILE_HIDDEN_SETTINGS_TABS).toContain("mcp");
    expect(GUEST_HIDDEN_SETTINGS_TABS).toContain("mcp");
    expect(visibleSettingsTabs(allSettingsTabs(t), { isMobile: true, midiAvailable: true }).map((tab) => tab.id)).not.toContain("mcp");
    expect(visibleSettingsTabs(allSettingsTabs(t), { isMobile: false, midiAvailable: true }).map((tab) => tab.id)).toContain("mcp");
  });
});
