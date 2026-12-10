import { useEffect } from "react";

import { isTauriApp } from "../transport/desktopApi";
import { startMcpChartBridge } from "./chartOpAnswers";

/** Mounted once at the app root. Renders nothing. */
export function McpChartBridge() {
  useEffect(() => {
    if (!isTauriApp) return undefined;
    let stop: (() => void) | undefined;
    let cancelled = false;
    void startMcpChartBridge()
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      stop?.();
    };
  }, []);
  return null;
}
