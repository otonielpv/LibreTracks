import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import QRCode from "qrcode";
import { openUrl } from "@tauri-apps/plugin-opener";

import { remoteLayoutUrl } from "@libretracks/shared/remoteLayouts";

import { isMobileApp, type RemoteServerInfo } from "../desktopApi";
import { RemoteLayoutPicker } from "./RemoteLayoutPicker";

type RemoteAccessCardProps = {
  remoteServerInfo: RemoteServerInfo | null;
};

export function RemoteAccessCard({ remoteServerInfo }: RemoteAccessCardProps) {
  const { t } = useTranslation();
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  /** The layout the code and the links open on; null: the device asks the
   * first time, and then opens on what it had. */
  const [layoutId, setLayoutId] = useState<string | null>(null);
  // Without a network the server only has the loopback address, which on the
  // phone means the phone itself: no code is better than that one.
  const addresses = remoteServerInfo?.addresses ?? [];
  const noNetwork = Boolean(remoteServerInfo) && addresses.length === 0;
  /** With several networks only the user knows which one the phone is on. */
  const [chosenOrigin, setChosenOrigin] = useState<string | null>(null);
  const address = addresses.find(({ origin }) => origin === chosenOrigin) ?? addresses[0];
  const ipUrl = address ? remoteLayoutUrl(address.origin, layoutId) : null;

  useEffect(() => {
    let cancelled = false;

    if (!ipUrl) {
      setQrDataUrl(null);
      return;
    }

    void QRCode.toDataURL(ipUrl, {
      margin: 1,
      width: 320,
      color: {
        dark: "#0f1917",
        light: "#ffffff",
      },
    }).then((dataUrl) => {
      if (!cancelled) {
        setQrDataUrl(dataUrl);
      }
    }).catch(() => {
      if (!cancelled) {
        setQrDataUrl(null);
      }
    });

    return () => {
      cancelled = true;
    };
  }, [ipUrl]);

  if (noNetwork) {
    return <p role="status">{t("remoteAccess.noNetwork")}</p>;
  }
  if (!remoteServerInfo || !ipUrl) {
    return null;
  }

  const hostnameUrl = remoteLayoutUrl(
    remoteServerInfo.localHostnameOrigin ?? `http://${remoteServerInfo.hostname}.local:${remoteServerInfo.port}`,
    layoutId,
  );

  return (
    <aside className="lt-remote-card" aria-label={t("remoteAccess.title")}>
      <div className="lt-remote-card-copy">
        <span className="lt-remote-card-eyebrow">{t("remoteAccess.eyebrow")}</span>
        <strong>{t("remoteAccess.title")}</strong>
        <ol className="lt-remote-steps">
          <li>{t("remoteAccess.sameNetwork")}</li>
          <li>{t("remoteAccess.description")}</li>
          <li>{t(layoutId ? "remoteAccess.stepDirect" : "remoteAccess.stepChoose")}</li>
        </ol>

        {addresses.length > 1 ? (
          <fieldset className="lt-remote-networks">
            <legend>{t("remoteAccess.networks")}</legend>
            {addresses.map(({ network, origin }) => (
              <label key={origin}>
                <input
                  type="radio"
                  name="lt-remote-network"
                  checked={origin === address?.origin}
                  onChange={() => setChosenOrigin(origin)}
                />
                <span>{network ? `${network} · ${new URL(origin).hostname}` : new URL(origin).hostname}</span>
              </label>
            ))}
          </fieldset>
        ) : null}

        <div className="lt-remote-link-row">
          <span>{t("remoteAccess.ipUrl")}</span>
          <a
            className="lt-remote-link"
            href={ipUrl}
            onClick={(event) => {
              event.preventDefault();
              void openUrl(ipUrl);
            }}
          >
            {ipUrl}
          </a>
        </div>
      </div>

      <div className="lt-remote-qr-shell">
        {qrDataUrl ? (
          <img className="lt-remote-qr" src={qrDataUrl} alt={t("remoteAccess.qrAlt")} />
        ) : (
          <div className="lt-remote-qr lt-remote-qr-placeholder" aria-hidden="true" />
        )}
      </div>

      <details className="lt-remote-more">
        <summary>{t("remoteAccess.moreOptions")}</summary>
        <div className="lt-remote-card-copy">
          <RemoteLayoutPicker value={layoutId} onChange={setLayoutId} />
          {!isMobileApp ? (
            <div className="lt-remote-link-row">
              <span>{t("remoteAccess.hostnameUrl")}</span>
              <a
                className="lt-remote-link"
                href={hostnameUrl}
                onClick={(event) => {
                  event.preventDefault();
                  void openUrl(hostnameUrl);
                }}
              >
                {hostnameUrl}
              </a>
              <small>{t("remoteAccess.hostnameHint")}</small>
            </div>
          ) : null}
        </div>
      </details>
    </aside>
  );
}
