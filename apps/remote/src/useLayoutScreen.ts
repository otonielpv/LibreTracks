import { useLayoutEffect, useMemo, useState, type RefObject } from "react";

import type { LayoutScreen } from "./builtInLayouts";
import type { LayoutPresetProfile } from "./remoteLayout";

/** Under this width there is no room for two columns (same as the styles). */
const NARROW_MAX_PX = 600;
/** Header and margins, for the first render, before anything is measured. */
const CHROME_ESTIMATE_PX = 64;

/** How many grid rows fit on screen, following rotation, the header and full
 * screen. */
export function useLayoutScreen(
  contentRef: RefObject<HTMLElement | null>,
  profile: LayoutPresetProfile,
  rowPx: number,
): LayoutScreen {
  const [size, setSize] = useState(() => ({
    narrow: window.innerWidth <= NARROW_MAX_PX,
    rows: Math.floor((window.innerHeight - CHROME_ESTIMATE_PX) / rowPx),
  }));

  useLayoutEffect(() => {
    const content = contentRef.current;
    if (!content) return;
    const measure = () => {
      const height = content.clientHeight;
      if (height <= 0) return;
      const wrap = content.querySelector(".layout-canvas-wrap");
      const style = wrap ? getComputedStyle(wrap) : null;
      const padding = parseFloat(style?.paddingTop || "0") + parseFloat(style?.paddingBottom || "0");
      const next = {
        narrow: content.clientWidth <= NARROW_MAX_PX,
        rows: Math.max(1, Math.floor((height - padding) / rowPx)),
      };
      setSize((current) => (current.narrow === next.narrow && current.rows === next.rows ? current : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    return () => observer.disconnect();
  }, [contentRef, rowPx]);

  return useMemo(() => ({ profile, ...size }), [profile, size]);
}
