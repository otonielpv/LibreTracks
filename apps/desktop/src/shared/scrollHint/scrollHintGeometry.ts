/** Sub-pixel layouts overflow by a pixel or two with nothing really hidden. */
const TOLERANCE_PX = 3;

export type ScrollAxis = "x" | "y";

type ScrollBox = Pick<
  HTMLElement,
  "scrollWidth" | "clientWidth" | "scrollHeight" | "clientHeight" | "scrollLeft" | "scrollTop"
>;

const canScroll = (overflow: string) => overflow === "auto" || overflow === "scroll";

/** The way the element can really be scrolled, or null when all of it fits. */
export function scrollAxis(
  el: ScrollBox,
  style: Pick<CSSStyleDeclaration, "overflowX" | "overflowY">,
): ScrollAxis | null {
  if (canScroll(style.overflowX) && el.scrollWidth - el.clientWidth > TOLERANCE_PX) return "x";
  if (canScroll(style.overflowY) && el.scrollHeight - el.clientHeight > TOLERANCE_PX) return "y";
  return null;
}

/** Whether there is hidden content before and after what is on screen. */
export function readScrollEnds(el: ScrollBox, axis: ScrollAxis): { start: boolean; end: boolean } {
  const position = axis === "x" ? el.scrollLeft : el.scrollTop;
  const max = axis === "x" ? el.scrollWidth - el.clientWidth : el.scrollHeight - el.clientHeight;
  return { start: position > TOLERANCE_PX, end: position < max - TOLERANCE_PX };
}

const FALLBACK_BACKGROUND: [number, number, number] = [19, 20, 20];

/** The colour behind the element: its own, or that of the nearest ancestor that paints one. */
export function opaqueBackground(el: Element): [number, number, number] {
  for (let node: Element | null = el; node; node = node.parentElement) {
    const channels = getComputedStyle(node).backgroundColor.match(/[\d.]+/g)?.map(Number);
    if (channels && channels.length >= 3 && (channels[3] ?? 1) > 0.9) {
      return [channels[0], channels[1], channels[2]];
    }
  }
  return FALLBACK_BACKGROUND;
}
