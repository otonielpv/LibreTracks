import { useEffect } from "react";
import { useTranslation } from "react-i18next";

import { isMobileApp, isTauriApp } from "@libretracks/shared/desktopApi";

import { listenToMcpActivity, mcpApi } from "./mcpApi";
import { useMcpStore } from "./mcpStore";
import "./mcp.css";

const TOAST_MS = 8000;

/** Follows the server's status and its activity into the store. */
function useMcpEvents() {
  useEffect(() => {
    if (!isTauriApp || isMobileApp) return () => {};
    const store = useMcpStore.getState();
    let disposed = false;
    let dispose: (() => void) | null = null;
    let toastTimer: ReturnType<typeof setTimeout> | null = null;
    void mcpApi.status().then((status) => !disposed && store.setStatus(status)).catch(() => {});
    void mcpApi.activity().then((rows) => !disposed && store.setActivity(rows)).catch(() => {});
    void listenToMcpActivity((entry) => {
      store.pushActivity(entry);
      // A change the assistant made: say so, with a one-click undo.
      if (entry.edit && entry.ok) {
        store.showToast({ id: entry.atMs, tool: entry.tool, summary: entry.summary });
        if (toastTimer) clearTimeout(toastTimer);
        toastTimer = setTimeout(() => useMcpStore.getState().clearToast(), TOAST_MS);
      }
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else dispose = unlisten;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      dispose?.();
      if (toastTimer) clearTimeout(toastTimer);
    };
  }, []);
}

/**
 * Mounted once at the app root: a toast when the assistant changes the
 * session, with a one-click undo. Pausing the AI lives in Settings → Assistant.
 */
export function McpRoot() {
  const { t } = useTranslation();
  useMcpEvents();
  const toast = useMcpStore((state) => state.toast);

  if (!isTauriApp || isMobileApp) return null;
  const undo = () => {
    useMcpStore.getState().clearToast();
    void mcpApi.undo().catch(() => {});
  };

  return (
    <>
      {toast ? (
        <div className="lt-mcp-toast" role="status">
          <span>{t("mcp.toast.changed", { tool: toast.tool })}</span>
          <button type="button" onClick={undo}>
            {t("mcp.toast.undo")}
          </button>
        </div>
      ) : null}
    </>
  );
}
