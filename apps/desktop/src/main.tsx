// Must be first: installs runtime polyfills for the older system WebKit on the
// macOS versions we support, before any other module runs.
import "./shared/legacy-polyfills";
import "./shared/i18n";
import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./app/App";
import { ErrorBoundary } from "./app/ErrorBoundary";
import { installGlobalErrorHandlers } from "./shared/errorLogging";
import { installBackdropClickGuard } from "./shared/backdropClickGuard";
import { isIOSApp, isMobileApp } from "./features/transport/desktopApi";
import { installKeepFieldAboveKeyboard } from "./features/transport/mobile/keepFieldAboveKeyboard";
import "./shared/styles.css";
import "./shared/faders.css";
import { getZoomedRectScale } from "./shared/zoomedRects";
import { applyThemeToDom } from "./shared/theme";
import { loadInstalledLanguages } from "./features/languages/languagePacks";
import { bootGuestMirrorMode } from "./features/network/guestMirrorBoot";

installGlobalErrorHandlers();
installBackdropClickGuard();

// Root hook for the mobile stylesheet section. The historical `.lt-android`
// class now names the shared touch layout used by both Tauri mobile targets.
if (isMobileApp) {
  document.documentElement.classList.add("lt-mobile");
  // Keep the historical hook while the existing touch rules migrate to the
  // platform-neutral `.lt-mobile` contract.
  document.documentElement.classList.add("lt-android");
}
if (isMobileApp && !isIOSApp) {
  installKeepFieldAboveKeyboard();
}
if (isIOSApp) {
  document.documentElement.classList.add("lt-ios");
  // Apaga el "text autosizing" de iOS, que agrandaba la letra de los menus al
  // rato de abrirlos. Va en linea y no solo en styles.css porque Lightning CSS
  // fusiona `-webkit-text-size-adjust` con la forma sin prefijo y se queda con
  // esta ultima, que el WKWebView no entiende: la regla del CSS no llegaba.
  document.documentElement.style.setProperty("-webkit-text-size-adjust", "100%");
}

// One line, once, on mobile: what the WebView believes it has to draw on.
// The simulator screenshots of 2026-09-12 showed the iPhone UI ending 124 pt
// short of the right edge (exactly twice the 62 pt notch inset) while the iPad
// filled its screen, and no amount of reading CSS can tell you whether the
// viewport is genuinely narrower or the layout is padding itself twice. This
// says which, from inside, on any device anyone ever reports.
if (isMobileApp) {
  window.setTimeout(() => {
    const probe = document.createElement("div");
    probe.style.cssText =
      "position:fixed;top:0;left:0;width:0;height:0;visibility:hidden;" +
      "padding-left:env(safe-area-inset-left,0px);" +
      "padding-right:env(safe-area-inset-right,0px);" +
      "padding-top:env(safe-area-inset-top,0px);" +
      "padding-bottom:env(safe-area-inset-bottom,0px);";
    document.body.appendChild(probe);
    const safe = getComputedStyle(probe);
    const shell = document.querySelector<HTMLElement>(".lt-app-shell");
    const rect = shell?.getBoundingClientRect();
    const report =
      `inner=${window.innerWidth}x${window.innerHeight} ` +
      `screen=${window.screen.width}x${window.screen.height} ` +
      `dpr=${window.devicePixelRatio} ` +
      `zoom=${getComputedStyle(document.documentElement).getPropertyValue("--lt-ui-zoom").trim() || "1"} ` +
      `rectScale=${getZoomedRectScale()} ` +
      `safe=L${safe.paddingLeft} R${safe.paddingRight} T${safe.paddingTop} B${safe.paddingBottom} ` +
      `shell=${rect ? `${Math.round(rect.width)}x${Math.round(rect.height)}@${Math.round(rect.left)},${Math.round(rect.top)}` : "<sin montar>"}`;
    console.log(`[LT_VIEWPORT] ${report}`);
    probe.remove();

  }, 1500);
}

// Tema de color antes del primer pintado, para que no parpadee el de por defecto.
applyThemeToDom();

// Network sessions: decide mirror mode (this device following a host) before
// anything loads, so no screen ever starts against the wrong session.
// Downloaded languages too: the first paint is already in the right one.
void Promise.allSettled([bootGuestMirrorMode(), loadInstalledLanguages()]).finally(() => {
  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </React.StrictMode>,
  );
});
