import { useTranslation } from "react-i18next";
import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { TourLauncherButton } from "../../tutorial/TourLauncherButton";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { networkNavState } from "../../network/networkNavState";
import { useNetworkSessionStore } from "../../network/networkSessionStore";
import { isMobileApp } from "../desktopApi";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import type { SidebarTab } from "../types";
import { useTimelineUIStore } from "../uiStore";

type SideNavProps = {
  activeSidebarTab: SidebarTab | null;
  isRemoteModalOpen: boolean;
  isSettingsModalOpen: boolean;
  onLibraryToggle: () => void;
  onCuesToggle?: () => void;
  onRemoteClick: () => void;
  onSettingsClick: () => void;
  /** Android: the FILE menu's two mobile entries live here instead of the
   * topbar, freeing the transport strip on narrow phone screens. */
  onSessionsClick?: () => void;
  onSaveClick?: () => void;
  canSave?: boolean;
  /** Android: toggles the file-actions submenu (import song / export session). */
  onFileActionsClick?: () => void;
  isFileActionsOpen?: boolean;
};

export function SideNav({
  activeSidebarTab,
  isRemoteModalOpen,
  isSettingsModalOpen,
  onLibraryToggle,
  onCuesToggle,
  onRemoteClick,
  onSettingsClick,
  onSessionsClick,
  onSaveClick,
  canSave = false,
  onFileActionsClick,
  isFileActionsOpen = false,
}: SideNavProps) {
  const { t } = useTranslation();
  const collapsed = useTimelineUIStore((state) => state.navigationCollapsed);
  const { canUseFiles } = useNetworkPermissions();
  const isNetworkModalOpen = useNetworkSessionStore((state) => state.isModalOpen);
  const openNetworkModal = useNetworkSessionStore((state) => state.openModal);
  const networkHost = useNetworkSessionStore((state) => state.host);
  const networkGuest = useNetworkSessionStore((state) => state.guest);
  const networkState = networkNavState(networkHost, networkGuest);

  if (collapsed) return null;

  return (
    <>
    <aside
      className="lt-side-nav"
      aria-label={t("transport.shell.navigation")}
    >
      {canUseFiles && isMobileApp && onSessionsClick ? (
        <button
          type="button"
          data-lt-tour={TOUR_TARGETS.sideNavSessions}
          aria-label={t("timelineTopbar.mobileSessions", {
            defaultValue: "Sesiones…",
          })}
          onClick={onSessionsClick}
        >
          <span className="material-symbols-outlined">folder_open</span>
          {t("timelineTopbar.mobileSessionsShort", {
            defaultValue: "Sesiones",
          })}
        </button>
      ) : null}
      {canUseFiles && isMobileApp && onSaveClick ? (
        <button
          type="button"
          aria-label={t("timelineTopbar.save")}
          disabled={!canSave}
          onClick={onSaveClick}
        >
          <span className="material-symbols-outlined">save</span>
          {t("timelineTopbar.saveShort", { defaultValue: "Guardar" })}
        </button>
      ) : null}
      {canUseFiles && isMobileApp && onFileActionsClick ? (
        <button
          type="button"
          className={isFileActionsOpen ? "is-active" : ""}
          aria-label={t("transport.shell.fileActions", {
            defaultValue: "Importar / Exportar",
          })}
          aria-expanded={isFileActionsOpen}
          data-lt-tour={TOUR_TARGETS.mobileFileActions}
          onClick={onFileActionsClick}
        >
          <span className="material-symbols-outlined">import_export</span>
          {t("transport.shell.fileActionsShort", { defaultValue: "Archivo" })}
        </button>
      ) : null}
      <button
        type="button"
        className={activeSidebarTab === "library" ? "is-active" : ""}
        data-lt-tour={TOUR_TARGETS.sideNavLibrary}
        aria-label={t("transport.shell.library")}
        disabled={!canUseFiles}
        onClick={onLibraryToggle}
      >
        <span className="material-symbols-outlined">library_music</span>
        {t("transport.shell.library")}
      </button>
      {onCuesToggle ? (
        <button
          type="button"
          className={activeSidebarTab === "cues" ? "is-active" : ""}
          aria-label={t("cues.nav")}
          disabled={!canUseFiles}
          onClick={onCuesToggle}
        >
          <span className="material-symbols-outlined">bolt</span>
          {t("cues.nav")}
        </button>
      ) : null}
      {canUseFiles && (
        <button
          type="button"
          className={isRemoteModalOpen ? "is-active" : ""}
          data-lt-tour={TOUR_TARGETS.sideNavRemote}
          aria-label={t("transport.shell.remote")}
          onClick={onRemoteClick}
        >
          <span className="material-symbols-outlined">phonelink</span>
          {t("transport.shell.remote")}
        </button>
      )}
      {FEATURE_FLAGS.networkSessions ? (
        <button
          type="button"
          className={`lt-network-nav${isNetworkModalOpen ? " is-active" : ""}`}
          aria-label={t("networkSession.title")}
          onClick={openNetworkModal}
        >
          <span className="material-symbols-outlined">hub</span>
          {networkGuest.joined && networkGuest.state === "connected"
            ? t("networkSession.sideNavGuest")
            : t("networkSession.sideNav")}
          {networkState ? (
            <span
              className={`lt-network-nav-dot${networkState === "ok" ? "" : ` is-${networkState}`}`}
              aria-hidden="true"
            />
          ) : null}
        </button>
      ) : null}
      <button
        type="button"
        className={isSettingsModalOpen ? "is-active" : ""}
        data-lt-tour={TOUR_TARGETS.sideNavSettings}
        aria-label={t("transport.shell.settings")}
        onClick={onSettingsClick}
      >
        <span className="material-symbols-outlined">settings</span>
        {t("transport.shell.settings")}
      </button>
      <TourLauncherButton />
    </aside>
    <ScrollHint />
    </>
  );
}
