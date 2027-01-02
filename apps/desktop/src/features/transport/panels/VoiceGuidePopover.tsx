import { memo, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { NetworkControls } from "../../network/NetworkControls";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";

import {
  VOICE_GUIDE_COUNT_STYLES,
  isVoiceGuideCountStyle,
  type AppSettings,
} from "@libretracks/shared/models";
import {
  AUX_FADER_SCALE,
  formatGainDb,
  gainToPosition,
  positionToGain,
} from "@libretracks/shared/faderScale";
import { PopoverShell } from "./PopoverShell";
import { useVoiceLanguageOptions } from "../../languages/languagesStore";
import { VoiceLanguageHint } from "../../languages/VoiceLanguageHint";
import { voiceGuideCountStyleLabel } from "../songs/songCountStyle";
import { useMidiMappable } from "../midi/MidiMappable";
import { useSongStore } from "../songStore";
import {
  guideJumpsOnlyActive,
  regionsMissingGuide,
  useGuideTrackPromptStore,
} from "../voiceGuide/guideTrackPrompt";
import { useCustomCuesStore } from "../voiceGuide/customCuesStore";
import { addCustomCues, removeCustomCue } from "../voiceGuide/customCueFiles";
import { isMobileApp } from "../desktopApi";

type RouteOption = { value: string; label: string };

type Props = {
  open: boolean;
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  settings: AppSettings;
  /** Base audio routing options; a "Monitor" entry is prepended internally. */
  routeOptions: RouteOption[];
  onClose: () => void;
  onChange: (patch: Partial<AppSettings>) => void;
  onVolumeDraftChange: (volume: number) => void;
  onCommitVolume: (volume: number) => void;
};

type ControlsProps = Omit<Props, "open" | "anchorRef" | "onClose">;

/** Anuncios personalizados: cuántos hay en la carpeta, abrirla para meter WAV
 * y actualizar la lista (y el banco de voces) sin reiniciar. En móvil no hay
 * carpeta que abrir: se añaden con el selector y se borran de la lista. */
function CustomCuesField() {
  const { t } = useTranslation();
  const { isGuest } = useNetworkPermissions();
  const cues = useCustomCuesStore((state) => state.cues);
  const refresh = useCustomCuesStore((state) => state.refresh);
  const openFolder = useCustomCuesStore((state) => state.openFolder);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  return (
    <div className="lt-pads-field lt-voice-guide-custom-cues">
      <span className="lt-pads-field-label">
        {t("transport.customCues.count", { count: cues.length })}
      </span>
      <span className="lt-voice-guide-custom-cues-hint">
        {t(isMobileApp ? "transport.customCues.hintMobile" : "transport.customCues.hint")}
      </span>
      {/* La lista de un invitado es la del anfitrión: aquí no hay qué borrar. */}
      {isMobileApp && !isGuest && cues.some((cue) => cue.removable) ? (
        <ul className="lt-voice-guide-custom-cues-list">
          {cues.filter((cue) => cue.removable).map((cue) => (
            <li key={cue.name}>
              <span>{cue.label}</span>
              <button
                type="button"
                aria-label={t("transport.customCues.delete", { name: cue.label })}
                onClick={() => void removeCustomCue(cue)}
              >
                <span className="material-symbols-outlined" aria-hidden="true">delete</span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      <div className="lt-voice-guide-custom-cues-actions">
        <button
          type="button"
          className="lt-pads-manage-btn"
          disabled={isMobileApp && isGuest}
          onClick={() => void (isMobileApp ? addCustomCues() : openFolder())}
        >
          {t(isMobileApp ? "transport.customCues.addAudio" : "transport.customCues.openFolder")}
        </button>
        <button type="button" className="lt-pads-manage-btn" onClick={() => void refresh()}>
          {t("transport.customCues.refresh")}
        </button>
      </div>
    </div>
  );
}

/** The voice guide's controls without the popover around them: the DAW's
 * popover wraps them, and the Setlist console shows them inline. */
export function VoiceGuideControls({
  settings,
  routeOptions,
  onChange,
  onVolumeDraftChange,
  onCommitVolume,
}: ControlsProps) {
  const { isGuest } = useNetworkPermissions();
  const { t } = useTranslation();
  // MIDI Map mode (plan midi-controllers, paso 05).
  const voiceVolumeMap = useMidiMappable("mixer:voice_guide:volume", t("midiMap.voiceGuide"));
  // «Solo en saltos»: canciones sin pista de guía (el aviso deja elegirla).
  const missingGuide = useSongStore((state) => regionsMissingGuide(state.song).length);
  const reopenGuidePrompt = useGuideTrackPromptStore((state) => state.reopen);
  const voiceLanguages = useVoiceLanguageOptions(settings.voiceGuideLanguage);

  // Voice guide can route to the local monitor; mirror the ordering the old
  // settings tab used (Monitor first, then the shared routing options).
  const outputOptions = useMemo(
    () => [
      {
        value: "monitor",
        label: t("trackHeader.monitor", { defaultValue: "Monitor" }),
      },
      ...routeOptions.filter((option) => option.value !== "monitor"),
    ],
    [routeOptions, t],
  );

  return (
    <NetworkControls permission="edit">
      <header className="lt-pads-popover-header">
        <span className="material-symbols-outlined" aria-hidden="true">
          campaign
        </span>
        <h3>
          {t("transport.settingsModal.voiceGuide", {
            defaultValue: "Voz guía",
          })}
        </h3>
      </header>

      <div className="lt-pads-controls">
        <label className="lt-pads-toggle">
          <input
            type="checkbox"
            checked={settings.voiceGuideEnabled}
            onChange={(event) =>
              onChange({ voiceGuideEnabled: event.target.checked })
            }
          />
          <span>
            {t("transport.settingsModal.voiceGuideDescription", {
              defaultValue: "Anunciar la sección y contar antes de cada marca.",
            })}
          </span>
        </label>

        {settings.voiceGuideEnabled ? (
          <>
            <label className="lt-pads-toggle">
              <input
                type="checkbox"
                checked={settings.voiceGuideJumpsOnly}
                onChange={(event) =>
                  onChange({ voiceGuideJumpsOnly: event.target.checked })
                }
              />
              <span>{t("transport.settingsModal.voiceGuideJumpsOnly")}</span>
            </label>
            {guideJumpsOnlyActive(settings) && missingGuide > 0 ? (
              <div className="lt-pads-field lt-voice-guide-missing">
                <span className="lt-pads-field-label">
                  {t("transport.settingsModal.voiceGuideMissingGuide", {
                    count: missingGuide,
                  })}
                </span>
                <button type="button" className="lt-pads-manage-btn" onClick={reopenGuidePrompt}>
                  {t("transport.settingsModal.voiceGuideMissingGuideChoose")}
                </button>
              </div>
            ) : null}

            <CustomCuesField />

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">
                {t("transport.settingsModal.voiceGuideLanguage", {
                  defaultValue: "Language",
                })}
              </span>
              <select
                className="lt-pads-select"
                value={settings.voiceGuideLanguage}
                onChange={(event) =>
                  onChange({ voiceGuideLanguage: event.target.value })
                }
              >
                {voiceLanguages.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
              <VoiceLanguageHint language={settings.voiceGuideLanguage} />
            </div>

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">
                {t("transport.settingsModal.voiceGuideOutput", {
                  defaultValue: "Voice guide output",
                })}
              </span>
              <select
                className="lt-pads-select"
                value={settings.voiceGuideOutput}
                disabled={isGuest}
                onChange={(event) =>
                  onChange({ voiceGuideOutput: event.target.value })
                }
              >
                {outputOptions.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">
                {t("transport.settingsModal.voiceGuideLeadBars", {
                  defaultValue: "Lead-in bars",
                })}
              </span>
              <select
                className="lt-pads-select"
                value={settings.voiceGuideLeadBars}
                onChange={(event) =>
                  onChange({ voiceGuideLeadBars: Number(event.target.value) })
                }
              >
                <option value={1}>1</option>
                <option value={2}>2</option>
              </select>
            </div>

            <label className="lt-pads-toggle">
              <input
                type="checkbox"
                checked={settings.voiceGuideCountInEnabled}
                onChange={(event) =>
                  onChange({ voiceGuideCountInEnabled: event.target.checked })
                }
              />
              <span>
                {t("transport.settingsModal.voiceGuideCountInDescription", {
                  defaultValue:
                    "Contar los tiempos restantes tras el nombre de la sección.",
                })}
              </span>
            </label>

            <div className="lt-pads-field">
              <span className="lt-pads-field-label">
                {t("transport.settingsModal.voiceGuideCountStyle")}
              </span>
              <select
                className="lt-pads-select"
                value={settings.voiceGuideCountStyle}
                disabled={!settings.voiceGuideCountInEnabled}
                title={t("transport.settingsModal.voiceGuideCountStyleHint")}
                aria-label={t("transport.settingsModal.voiceGuideCountStyle")}
                onChange={(event) => {
                  const style = event.target.value;
                  if (isVoiceGuideCountStyle(style)) {
                    onChange({ voiceGuideCountStyle: style });
                  }
                }}
              >
                {VOICE_GUIDE_COUNT_STYLES.map((style) => (
                  <option key={style} value={style}>
                    {voiceGuideCountStyleLabel(t, style)}
                  </option>
                ))}
              </select>
            </div>

            <div className={`lt-pads-field ${voiceVolumeMap.className}`}>
                {voiceVolumeMap.overlay}
              <span className="lt-pads-field-label">
                {t("transport.settingsModal.voiceGuideVolume", {
                  defaultValue: "Voice volume",
                })}
                <span className="lt-pads-volume-value">
                  {formatGainDb(settings.voiceGuideVolume)} dB
                </span>
              </span>
              <input
                type="range"
                className="lt-pads-fader lt-fader is-volume"
                min={0}
                max={1}
                step={0.001}
                value={gainToPosition(settings.voiceGuideVolume, AUX_FADER_SCALE)}
                aria-label={t("transport.settingsModal.voiceGuideVolume", {
                  defaultValue: "Voice volume",
                })}
                onChange={(event) =>
                  onVolumeDraftChange(
                    positionToGain(Number(event.target.value), AUX_FADER_SCALE),
                  )
                }
                onPointerUp={(event) =>
                  onCommitVolume(
                    positionToGain(
                      Number(event.currentTarget.value),
                      AUX_FADER_SCALE,
                    ),
                  )
                }
                onBlur={(event) =>
                  onCommitVolume(
                    positionToGain(
                      Number(event.currentTarget.value),
                      AUX_FADER_SCALE,
                    ),
                  )
                }
              />
            </div>
        </>
      ) : null}
    </div>
    </NetworkControls>
  );
}

function VoiceGuidePopoverImpl({
  open,
  anchorRef,
  onClose,
  ...controls
}: Props) {
  const { t } = useTranslation();

  return (
    <PopoverShell
      open={open}
      anchorRef={anchorRef}
      ariaLabel={t("transport.settingsModal.voiceGuide", {
        defaultValue: "Voice guide",
      })}
      onClose={onClose}
    >
      <VoiceGuideControls {...controls} />
    </PopoverShell>
  );
}

export const VoiceGuidePopover = memo(VoiceGuidePopoverImpl);
