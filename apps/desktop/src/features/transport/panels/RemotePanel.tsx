import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { RemoteServerInfo } from "@libretracks/shared/models";
import {
  getRemoteServerInfo,
  getRemoteStartOnLaunch,
  setRemoteEnabled,
  setRemoteStartOnLaunch,
} from "../desktopApi";
import { RemoteAccessCard } from "./RemoteAccessCard";
import { RemoteFirewallNotice } from "./RemoteFirewallNotice";
import { recordProductEvent } from "../../telemetry/telemetry";
import { useDismissOnBack } from "../mobile/backNavigation";

type RemotePanelProps = {
  isOpen: boolean;
  onClose: () => void;
};

function sameAddress(a: RemoteServerInfo | null | undefined, b: RemoteServerInfo | null) {
  return JSON.stringify(a) === JSON.stringify(b);
}

export function RemotePanel({ isOpen, onClose }: RemotePanelProps) {
  // The server can be switched off, so the panel reads its own state each time
  // it opens. `undefined` = not read yet.
  const [info, setLiveInfo] = useState<RemoteServerInfo | null | undefined>(undefined);
  const [isBusy, setIsBusy] = useState(false);
  const [startOnLaunch, setStartOnLaunch] = useState(false);
  // En Android, atras cierra este overlay en vez de salir de la aplicacion.
  useDismissOnBack(onClose, isOpen);
  const { t } = useTranslation();

  useEffect(() => {
    if (isOpen) recordProductEvent("feature_remote_panel");
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    const readInfo = () =>
      void getRemoteServerInfo()
        .then((next) => {
          if (!cancelled) setLiveInfo((current) => (sameAddress(current, next) ? current : next));
        })
        .catch(() => {});
    readInfo();
    // The address follows the network: joining the Wi-Fi with the panel open
    // must change the code.
    const poll = window.setInterval(readInfo, 3_000);
    void getRemoteStartOnLaunch()
      .then((value) => {
        if (!cancelled) setStartOnLaunch(value);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      window.clearInterval(poll);
    };
  }, [isOpen]);

  const toggleRemote = (enabled: boolean) => {
    setIsBusy(true);
    void setRemoteEnabled(enabled)
      .then(setLiveInfo)
      .catch(() => {})
      .finally(() => setIsBusy(false));
  };

  if (!isOpen) {
    return null;
  }

  return (
    <div className="lt-modal-backdrop">
      <section
        className="lt-settings-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="lt-remote-modal-title"
        onClick={(event) => event.stopPropagation()}
      >
        <header className="lt-settings-modal-header">
          <div>
            <span className="lt-settings-modal-eyebrow">
              {t("remoteAccess.eyebrow")}
            </span>
            <h2 id="lt-remote-modal-title">{t("remoteAccess.title")}</h2>
          </div>
          <button
            type="button"
            className="lt-settings-modal-close"
            onClick={onClose}
          >
            <span className="material-symbols-outlined">close</span>
            {t("common.close")}
          </button>
        </header>
        <div className="lt-settings-modal-body">
          {/* Antes del QR a proposito: de nada sirve escanearlo si Windows
              va a tirar la conexion del movil. No renderiza nada cuando no hay
              problema que arreglar. */}
          <label className="lt-remote-toggle">
            <input
              type="checkbox"
              checked={Boolean(info)}
              disabled={isBusy || info === undefined}
              onChange={(event) => toggleRemote(event.target.checked)}
            />
            <span>
              <strong>{t("remoteAccess.enable")}</strong>
              <small>{t("remoteAccess.enableHint")}</small>
            </span>
          </label>
          <label className="lt-remote-toggle">
            <input
              type="checkbox"
              checked={startOnLaunch}
              onChange={(event) => {
                const next = event.target.checked;
                setStartOnLaunch(next);
                void setRemoteStartOnLaunch(next).catch(() => setStartOnLaunch(!next));
              }}
            />
            <span>
              <strong>{t("remoteAccess.startOnLaunch")}</strong>
              <small>{t("remoteAccess.startOnLaunchHint")}</small>
            </span>
          </label>
          {info ? (
            <>
              <RemoteFirewallNotice />
              <RemoteAccessCard remoteServerInfo={info} />
            </>
          ) : null}
        </div>
      </section>
    </div>
  );
}
