/**
 * Counts clicks on download and store links, per page.
 *
 * No cookies, storage or identifiers: it sends the page path, the kind of link
 * and, on a download page, which page of this site led there. The server adds
 * one to a daily total (functions/api/site/click.ts).
 */
export type ClickTarget =
  | "download_page"
  | "windows"
  | "macos"
  | "linux"
  | "github"
  | "app_store"
  | "google_play";

const DOWNLOAD_PAGE = /^\/(?:(?:es|pt)\/)?download\/$/;
const withSlash = (path: string) => (path.endsWith("/") ? path : `${path}/`);

export function clickTarget(href: string, origin: string): ClickTarget | null {
  let url: URL;
  try {
    url = new URL(href, origin);
  } catch {
    return null;
  }
  if (url.origin === origin) return DOWNLOAD_PAGE.test(withSlash(url.pathname)) ? "download_page" : null;
  if (url.hostname === "apps.apple.com") return "app_store";
  if (url.hostname === "play.google.com") return "google_play";
  if (url.hostname !== "github.com" || !/^\/otonielpv\/LibreTracks\/releases(?:\/|$)/i.test(url.pathname)) return null;
  if (/\.(?:exe|msi)$/i.test(url.pathname)) return "windows";
  if (/\.dmg$/i.test(url.pathname)) return "macos";
  if (/\.(?:appimage|deb|rpm)$/i.test(url.pathname)) return "linux";
  return "github";
}

/** The page of this site that led to a download page, or "" when unknown. */
export function clickSource(path: string, referrer: string, origin: string): string {
  if (!DOWNLOAD_PAGE.test(path) || !referrer) return "";
  try {
    const url = new URL(referrer);
    const source = withSlash(url.pathname);
    return url.origin === origin && !DOWNLOAD_PAGE.test(source) ? source : "";
  } catch {
    return "";
  }
}

export function trackDownloadClicks(): void {
  const { origin, pathname } = window.location;
  const path = withSlash(pathname);
  if (/^\/(?:es\/)?admin\//.test(path)) return;

  const onClick = (event: MouseEvent) => {
    // auxclick also fires for the right button, which opens a menu, not a link.
    if (event.type === "auxclick" && event.button !== 1) return;
    const link = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>("a[href]") : null;
    const target = link && clickTarget(link.href, origin);
    if (!target || (target === "download_page" && DOWNLOAD_PAGE.test(path))) return;
    navigator.sendBeacon?.(
      "/api/site/click",
      JSON.stringify({ path, source: clickSource(path, document.referrer, origin), target }),
    );
  };
  // Capture: the installer links cancel their own click to show a dialog.
  document.addEventListener("click", onClick, { capture: true });
  document.addEventListener("auxclick", onClick, { capture: true });
}
