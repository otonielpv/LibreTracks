import { useState } from "react";
import { useTranslation } from "react-i18next";

import { isMobileApp, pickDriveFiles, type PickedCloudFiles } from "../desktopApi";
import { isCloudTransferCancellation, useCloudStore } from "./cloudStore";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

/**
 * "Add files from my Drive": Google only shows the app the files it uploaded
 * itself, so a package put there from the website has to be chosen once by the
 * user, in Google's own picker. Not on phones, where that picker does not
 * exist in this form.
 */
export function AddFromDrive({ onAdded }: { onAdded: () => void }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [picked, setPicked] = useState<PickedCloudFiles | null>(null);

  if (isMobileApp) return null;

  const pick = async () => {
    setBusy(true);
    setPicked(null);
    useCloudStore.setState({ error: null });
    try {
      setPicked(await pickDriveFiles());
      onAdded();
    } catch (error) {
      void recordFlowFailure("cloud", error);
      if (!isCloudTransferCancellation(error)) {
        useCloudStore.setState({ error: error instanceof Error ? error.message : String(error) });
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="lt-cloud-add-drive">
      <p className="lt-cloud-note">{t("transport.cloud.addFromDrive.hint")}</p>
      <button type="button" className="lt-link-button" disabled={busy} onClick={() => void pick()}>
        {busy ? t("transport.cloud.addFromDrive.waiting") : t("transport.cloud.addFromDrive.button")}
      </button>
      {picked ? (
        <div role="status">
          <p className="lt-cloud-note">
            {t("transport.cloud.addFromDrive.added", { count: picked.added.length })}
          </p>
          {picked.elsewhere.length > 0 ? (
            <p className="lt-cloud-note">
              {t("transport.cloud.addFromDrive.elsewhere", { names: picked.elsewhere.join(", ") })}
            </p>
          ) : null}
          {picked.notPackages.length > 0 ? (
            <p className="lt-cloud-note">
              {t("transport.cloud.addFromDrive.notPackages", { names: picked.notPackages.join(", ") })}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
