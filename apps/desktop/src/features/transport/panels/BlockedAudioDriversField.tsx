import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { BlockedAudioDriver } from "@libretracks/shared/models";
import {
  getBlockedAudioDrivers,
  unblockAudioDriver,
} from "@libretracks/shared/desktopApi";

type BlockedAudioDriversFieldProps = {
  /** Changes whenever the device list was fetched again: a scan may have just
   * blocked a driver, so the list is read again. */
  refreshKey: unknown;
  disabled?: boolean;
  /** Forced device scan, run after unblocking so the driver is probed again. */
  onRefreshAudioDevices: () => void;
};

/**
 * ASIO drivers hidden because loading one closed the probe process (Windows,
 * see infra/audio_driver_probe.rs). Nothing is hidden silently: each one is
 * listed with why, and can be tried again. Renders nothing when none is.
 */
export function BlockedAudioDriversField({
  refreshKey,
  disabled = false,
  onRefreshAudioDevices,
}: BlockedAudioDriversFieldProps) {
  const { t } = useTranslation();
  const [drivers, setDrivers] = useState<BlockedAudioDriver[]>([]);

  const load = useCallback(() => {
    void getBlockedAudioDrivers()
      .then(setDrivers)
      .catch(() => setDrivers([]));
  }, []);

  useEffect(() => {
    load();
  }, [load, refreshKey]);

  if (drivers.length === 0) {
    return null;
  }

  const retry = (driver: BlockedAudioDriver) => {
    void unblockAudioDriver(driver.backend, driver.deviceName)
      .then(() => {
        setDrivers((current) =>
          current.filter(
            (entry) =>
              entry.backend !== driver.backend ||
              entry.deviceName !== driver.deviceName,
          ),
        );
        onRefreshAudioDevices();
      })
      .catch(load);
  };

  return (
    <div className="lt-settings-field" data-testid="blocked-audio-drivers">
      <span className="lt-settings-field-label">
        {t("transport.settingsModal.blockedAudioDrivers")}
      </span>
      <small>{t("transport.settingsModal.blockedAudioDriversHint")}</small>
      <ul className="lt-blocked-audio-drivers">
        {drivers.map((driver) => (
          <li key={`${driver.backend}::${driver.deviceName}`}>
            <span>
              <strong>
                {driver.backend} · {driver.deviceName}
              </strong>
              <small>{driver.reason}</small>
            </span>
            <button
              type="button"
              className="lt-secondary-button"
              disabled={disabled}
              onClick={() => retry(driver)}
            >
              {t("transport.settingsModal.blockedAudioDriverRetry")}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
