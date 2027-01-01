import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { AudioDeviceDescriptor } from "@libretracks/shared/models";

type AudioDriverPanelFieldProps = {
  devices: AudioDeviceDescriptor[];
  /** stableId of the selected device; only ASIO ones have their own window. */
  selectedId: string;
  disabled?: boolean;
  /** Resolves once the user closes the driver's window. */
  onOpen: (deviceName: string) => Promise<void>;
};

/**
 * Opens the ASIO driver's own settings window. ASIO4ALL, for one, only offers
 * the outputs switched on there, and keeps that choice per program.
 */
export function AudioDriverPanelField({
  devices,
  selectedId,
  disabled = false,
  onOpen,
}: AudioDriverPanelFieldProps) {
  const { t } = useTranslation();
  const [isOpen, setIsOpen] = useState(false);

  const device = devices.find((entry) => entry.stableId === selectedId);
  if (device?.backend !== "asio") {
    return null;
  }

  return (
    <div className="lt-settings-field" data-testid="audio-driver-panel">
      <span className="lt-settings-field-label">
        {t("transport.settingsModal.audioDriverPanelLabel")}
      </span>
      <button
        type="button"
        className="lt-secondary-button"
        disabled={disabled || isOpen}
        onClick={() => {
          setIsOpen(true);
          void onOpen(device.name).finally(() => setIsOpen(false));
        }}
      >
        {isOpen
          ? t("transport.settingsModal.audioDriverPanelOpen")
          : t("transport.settingsModal.audioDriverPanel")}
      </button>
      <small>{t("transport.settingsModal.audioDriverPanelHint")}</small>
    </div>
  );
}
