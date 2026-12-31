import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { BUILT_IN_LAYOUT_IDS, type LibraryLayout } from "@libretracks/shared/remoteLayouts";

import { confirmDialog, promptDialog } from "../../../shared/dialog/dialogService";
import {
  deleteRemoteLayout,
  isTauriApp,
  listRemoteLayouts,
  listenToRemoteLayouts,
  renameRemoteLayout,
} from "../desktopApi";

type RemoteLayoutPickerProps = {
  /** Null: whatever each device had. */
  value: string | null;
  onChange: (id: string | null) => void;
};

/** Which layout the QR code gives to a device, and care of the saved ones
 * (they are made on the remote itself). */
export function RemoteLayoutPicker({ value, onChange }: RemoteLayoutPickerProps) {
  const { t } = useTranslation();
  const [layouts, setLayouts] = useState<LibraryLayout[]>([]);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    if (!isTauriApp) return;
    let stopped = false;
    let updated = false;
    let unlisten: (() => void) | null = null;
    void listenToRemoteLayouts((next) => {
      updated = true;
      if (!stopped) setLayouts(next);
    })
      .then((stop) => {
        if (stopped) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    void listRemoteLayouts()
      .then((next) => {
        if (!stopped && !updated) setLayouts(next);
      })
      .catch(() => {});
    return () => {
      stopped = true;
      unlisten?.();
    };
  }, []);

  const saved = layouts.find((layout) => layout.id === value) ?? null;
  const isBuiltIn = (BUILT_IN_LAYOUT_IDS as readonly string[]).includes(value ?? "");

  // Deleted from elsewhere: the code must not send anyone to it.
  const gone = value !== null && !saved && !isBuiltIn;
  useEffect(() => {
    if (gone) onChange(null);
  }, [gone, onChange]);

  const apply = (change: Promise<LibraryLayout[]>) => {
    setFailed(false);
    void change.then(setLayouts).catch(() => setFailed(true));
  };

  const rename = async (layout: LibraryLayout) => {
    const name = (await promptDialog(t("remoteAccess.layouts.newName"), layout.name))?.trim();
    if (name && name !== layout.name) apply(renameRemoteLayout(layout.id, name));
  };

  const remove = async (layout: LibraryLayout) => {
    if (await confirmDialog(t("remoteAccess.layouts.deleteConfirm", { name: layout.name }))) {
      apply(deleteRemoteLayout(layout.id));
    }
  };

  return (
    <div className="lt-remote-layouts">
      <label htmlFor="lt-remote-layout">{t("remoteAccess.layouts.label")}</label>
      <div className="lt-remote-layouts-row">
        <select
          id="lt-remote-layout"
          value={gone ? "" : (value ?? "")}
          onChange={(event) => onChange(event.target.value || null)}
        >
          <option value="">{t("remoteAccess.layouts.own")}</option>
          {layouts.length > 0 ? (
            <optgroup label={t("remoteAccess.layouts.saved")}>
              {layouts.map((layout) => (
                <option key={layout.id} value={layout.id}>
                  {layout.name}
                </option>
              ))}
            </optgroup>
          ) : null}
          <optgroup label={t("remoteAccess.layouts.builtIn")}>
            {BUILT_IN_LAYOUT_IDS.map((id) => (
              <option key={id} value={id}>
                {t(`remoteAccess.layouts.${id.slice("builtin-".length)}`)}
              </option>
            ))}
          </optgroup>
        </select>
        {saved ? (
          <>
            <button type="button" onClick={() => void rename(saved)}>
              {t("remoteAccess.layouts.rename")}
            </button>
            <button type="button" onClick={() => void remove(saved)}>
              {t("remoteAccess.layouts.delete")}
            </button>
          </>
        ) : null}
      </div>
      {failed ? (
        <p className="lt-remote-layouts-error" role="alert">
          {t("remoteAccess.layouts.failed")}
        </p>
      ) : null}
      <p>{t(value ? "remoteAccess.layouts.hint" : "remoteAccess.layouts.ownHint")}</p>
    </div>
  );
}
