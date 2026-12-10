import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { MCP_TOOL_SETS, mcpApi, type McpRole } from "./mcpApi";
import { createMcpSettingsHandlers } from "./mcpSettingsHandlers";
import { claudeCodeCommand, claudeDesktopConfig, codexConfig, jsonConfig, TOKEN_PLACEHOLDER, type McpSnippetKind } from "./mcpSnippets";
import { useMcpStore } from "./mcpStore";
import { useSetlistLayout, type SetlistLayoutClass } from "../transport/setlist/useSetlistLayout";
import "./mcp.css";

/** Rows of the activity log shown at each size. */
const LOG_ROWS: Record<SetlistLayoutClass, number> = { wide: 12, medium: 8, short: 4 };

const ROLES: readonly McpRole[] = ["viewer", "controller", "editor"];

function timeOf(atMs: number): string {
  return new Date(atMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/**
 * Settings → Assistant (AI). Desktop only: the server lives in this app. It
 * is off until the user turns it on; the token is never shown, only copied.
 * `layoutClass` forces a size (tests); otherwise the panel measures itself.
 */
export function McpSettingsTab({ layoutClass }: { layoutClass?: SetlistLayoutClass }) {
  const { t } = useTranslation();
  const rootRef = useRef<HTMLElement | null>(null);
  const layout = useSetlistLayout(rootRef, layoutClass);
  const status = useMcpStore((state) => state.status);
  const activity = useMcpStore((state) => state.activity);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [confirmRegenerate, setConfirmRegenerate] = useState(false);
  const [rootDraft, setRootDraft] = useState("");
  const [filter, setFilter] = useState("");

  const handlers = useMemo(
    () =>
      createMcpSettingsHandlers({
        api: mcpApi,
        setStatus: (next) => useMcpStore.getState().setStatus(next),
        setActivity: (rows) => useMcpStore.getState().setActivity(rows),
        clearActivity: () => useMcpStore.getState().clearActivity(),
        getStatus: () => useMcpStore.getState().status,
        writeClipboard: (text) => navigator.clipboard.writeText(text),
        onError: setError,
        onCopied: setCopied,
      }),
    [],
  );

  useEffect(() => {
    void handlers.refresh();
  }, [handlers]);

  const on = Boolean(status?.enabled);
  const short = layout === "short";
  const url = status?.url ?? null;
  const rows = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    const matching = needle
      ? activity.filter((row) => `${row.tool} ${row.summary} ${row.message ?? ""}`.toLowerCase().includes(needle))
      : activity;
    return matching.slice(0, LOG_ROWS[layout]);
  }, [activity, filter, layout]);

  const snippet = (kind: McpSnippetKind, text: string) => (
    <details className="lt-mcp-snippet" open={layout === "wide"}>
      <summary>{t(`mcp.settings.snippet.${kind}`)}</summary>
      <pre>{text}</pre>
      <button type="button" className="lt-secondary-button" onClick={() => void handlers.copySnippet(kind)}>
        {copied === kind ? t("mcp.settings.copied") : t("mcp.settings.copy")}
      </button>
    </details>
  );

  return (
    <section
      ref={rootRef}
      className={`lt-settings-tab-panel lt-mcp lt-mcp--${layout}`}
      data-layout={layout}
      role="tabpanel"
      id="lt-settings-panel-mcp"
      aria-labelledby="lt-settings-tab-mcp"
    >
      {!short ? <p className="lt-mcp-intro">{t("mcp.settings.intro")}</p> : null}

      <label className="lt-settings-toggle">
        <input
          type="checkbox"
          checked={on}
          aria-label={t("mcp.settings.enable")}
          onChange={(event) => void handlers.setEnabled(event.target.checked)}
        />
        <span className="lt-settings-toggle-copy">
          <strong>{t("mcp.settings.enable")}</strong>
          {!short ? <small>{t("mcp.settings.enableHelp")}</small> : null}
        </span>
      </label>
      {error ? (
        <p className="lt-mcp-error" role="alert">
          {error}
        </p>
      ) : null}

      {on && status ? (
        <>
          <p className="lt-mcp-state" role="status">
            {status.running
              ? t("mcp.settings.running", { port: status.port })
              : t("mcp.settings.notRunning")}
            {status.paused ? ` · ${t("mcp.settings.paused")}` : ""}
          </p>
          <button
            type="button"
            className="lt-secondary-button lt-mcp-pause"
            aria-pressed={status.paused}
            onClick={() => void handlers.setPaused(!status.paused)}
          >
            {status.paused ? t("mcp.pill.resume") : t("mcp.pill.pause")}
          </button>

          <div className="lt-settings-field" role="radiogroup" aria-label={t("mcp.settings.role")}>
            <span>{t("mcp.settings.role")}</span>
            <div className="lt-mcp-roles">
              {ROLES.map((role) => (
                <label key={role} className="lt-mcp-option" data-checked={status.role === role}>
                  <input
                    type="radio"
                    name="lt-mcp-role"
                    value={role}
                    checked={status.role === role}
                    onChange={() => void handlers.setRole(role)}
                  />
                  {t(`mcp.roles.${role}`)}
                </label>
              ))}
            </div>
            {!short ? <small>{t(`mcp.settings.roleHelp.${status.role}`)}</small> : null}
          </div>

          <fieldset className="lt-mcp-sets">
            <legend>{t("mcp.settings.sets")}</legend>
            <div className="lt-mcp-chips">
            {MCP_TOOL_SETS.map((name) => (
              <label key={name} className="lt-mcp-set lt-mcp-option" data-checked={!status.disabledSets.includes(name)}>
                <input
                  type="checkbox"
                  checked={!status.disabledSets.includes(name)}
                  onChange={(event) => void handlers.setSetEnabled(name, event.target.checked)}
                />
                {t(`mcp.sets.${name}`)}
              </label>
            ))}
            </div>
            {!short ? <small>{t("mcp.settings.setsHelp")}</small> : null}
          </fieldset>

          <label className="lt-settings-toggle">
            <input
              type="checkbox"
              checked={status.allowEditWhilePlaying}
              aria-label={t("mcp.settings.allowEdit")}
              onChange={(event) => void handlers.setAllowEditPlaying(event.target.checked)}
            />
            <span className="lt-settings-toggle-copy">
              <strong>{t("mcp.settings.allowEdit")}</strong>
              <small>{t("mcp.settings.allowEditHelp")}</small>
            </span>
          </label>

          <h3>{t("mcp.settings.connect")}</h3>
          {url ? (
            <>
              <div className="lt-mcp-row">
                <code aria-label={t("mcp.settings.url")}>{url}</code>
                <button type="button" className="lt-secondary-button" onClick={() => void handlers.copyUrl()}>
                  {copied === "url" ? t("mcp.settings.copied") : t("mcp.settings.copyUrl")}
                </button>
              </div>
              <div className="lt-mcp-row">
                <code aria-label={t("mcp.settings.token")}>{TOKEN_PLACEHOLDER}</code>
                <button type="button" className="lt-secondary-button" onClick={() => void handlers.copyToken()}>
                  {copied === "token" ? t("mcp.settings.copied") : t("mcp.settings.copyToken")}
                </button>
                {confirmRegenerate ? (
                  <span className="lt-mcp-confirm" role="alertdialog" aria-label={t("mcp.settings.regenerate")}>
                    {t("mcp.settings.regenerateAsk")}
                    <button
                      type="button"
                      className="lt-secondary-button"
                      onClick={() => {
                        setConfirmRegenerate(false);
                        void handlers.regenerateToken();
                      }}
                    >
                      {t("mcp.settings.regenerateYes")}
                    </button>
                    <button type="button" className="lt-secondary-button" onClick={() => setConfirmRegenerate(false)}>
                      {t("mcp.settings.cancel")}
                    </button>
                  </span>
                ) : (
                  <button type="button" className="lt-secondary-button" onClick={() => setConfirmRegenerate(true)}>
                    {t("mcp.settings.regenerate")}
                  </button>
                )}
              </div>
              {snippet("claudeCode", claudeCodeCommand(url, TOKEN_PLACEHOLDER))}
              {snippet("json", jsonConfig(url, TOKEN_PLACEHOLDER))}
              {snippet("claudeDesktop", claudeDesktopConfig())}
              {snippet("codex", codexConfig(url))}
            </>
          ) : (
            <p>{t("mcp.settings.noUrl")}</p>
          )}

          <h3>{t("mcp.settings.folders")}</h3>
          {!short ? <small>{t("mcp.settings.foldersHelp")}</small> : null}
          <ul className="lt-mcp-folders">
            {status.extraRoots.map((root) => (
              <li key={root}>
                <code>{root}</code>
                <button type="button" className="lt-secondary-button" aria-label={t("mcp.settings.removeFolder", { folder: root })} onClick={() => void handlers.removeRoot(root)}>
                  {t("mcp.settings.remove")}
                </button>
              </li>
            ))}
          </ul>
          <form
            className="lt-mcp-row"
            onSubmit={(event) => {
              event.preventDefault();
              void handlers.addRoot(rootDraft).then(() => setRootDraft(""));
            }}
          >
            <input
              aria-label={t("mcp.settings.folderPath")}
              value={rootDraft}
              onChange={(event) => setRootDraft(event.target.value)}
            />
            <button type="submit" className="lt-secondary-button">{t("mcp.settings.addFolder")}</button>
          </form>

          <h3>{t("mcp.settings.activity")}</h3>
          <div className="lt-mcp-row">
            <input
              aria-label={t("mcp.settings.filter")}
              placeholder={t("mcp.settings.filter")}
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
            />
            <button type="button" className="lt-secondary-button" onClick={() => void handlers.clearActivity()}>
              {t("mcp.settings.clear")}
            </button>
          </div>
          {rows.length === 0 ? (
            <p className="lt-mcp-empty">{t("mcp.settings.noActivity")}</p>
          ) : (
            <ul className="lt-mcp-log" aria-label={t("mcp.settings.activity")}>
              {rows.map((row) => (
                <li key={`${row.atMs}-${row.tool}-${row.durationMs}-${row.summary}`} data-ok={row.ok}>
                  <span className="lt-mcp-dot" aria-hidden="true" />
                  <time>{timeOf(row.atMs)}</time>
                  <strong>{row.tool}</strong>
                  <span className="lt-mcp-summary">{row.summary}</span>
                  <span className="lt-mcp-result">{row.ok ? t("mcp.settings.ok") : row.message ?? t("mcp.settings.failed")}</span>
                </li>
              ))}
            </ul>
          )}
        </>
      ) : null}
    </section>
  );
}
