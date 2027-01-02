import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { TopMenuSubmenu } from "./TopMenuSubmenu";
import { useTimelineUIStore } from "../uiStore";
import { VideoOutputBadge } from "../video/VideoOutputBadge";
import { useReferenceExportStore } from "../reference/referenceExportStore";
import { referenceBlockedNow } from "../reference/useReferenceMode";
import { useEffect, useState } from "react";
import type { KeyboardEvent, ReactNode, RefObject } from "react";
import { useTranslation } from "react-i18next";

import {
  getSongBaseBpm,
  isMobileApp,
  type PlaybackState,
} from "../desktopApi";
import { useSongStore } from "../songStore";
import {
  clearRecentSessions,
  loadRecentSessions,
  type RecentSessionEntry,
} from "../recentSessions";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";
import { ResourceMeter } from "../panels/ResourceMeter";
import {
  sanitizeBpmDraft,
  sanitizeTimeSignatureDraft,
} from "../tempo/tempoFieldInput";
import { AudioDeviceStatusBadge } from "../AudioDeviceStatusBadge";
import { MidiDeviceStatusBadge } from "../MidiDeviceStatusBadge";
import { NetworkSessionBadge } from "../../network/NetworkSessionBadge";
import { RedundancyBadge } from "../../redundancy/RedundancyBadge";
import { LyricsStatusPill } from "../../lyrics/LyricsStatusPill";
import { useTransportGuard } from "../../redundancy/useTransportGuard";
import { requestAppClose } from "../../appClose/appCloseService";
import { FadeStopButton } from "./FadeStopButton";
import { SongGapVampButton } from "./SongGapVampButton";
import { DeviceStatusSlot } from "./DeviceStatusSlot";
import { openLevelSongs } from "../levelSongs/levelSongsStore";
import { openCollectFiles } from "../collectFiles/collectFilesStore";
import { openBatchSongAnalysis } from "../songAnalysis/songAnalysisStore";
import { openApplyCuesToAll } from "../cues/applyCuesActions";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { openMixSceneEditor } from "../panels/mixScenes/mixSceneEditorStore";
import { openRenderSong } from "../render/renderStore";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import { NetworkControls } from "../../network/NetworkControls";
import { PlanImportMenuItem } from "../../chartSources/PlanImportButton";
import { NavigationToggle } from "../shell/NavigationToggle";
import { MidiMappable } from "../midi/MidiMappable";

type TimelineTopbarProps = {
  openTopMenu: "file" | null;
  menuBarRef: RefObject<HTMLDivElement | null>;
  canPersistProject: boolean;
  isProjectEmpty: boolean;
  tempoDraft: string;
  timeSignatureDraft: string;
  tempoSourceLabel: ReactNode;
  displayedBpm: number;
  displayedTimeSignature: string;
  musicalPositionLabel: string;
  readoutPositionSecondsLabel: string;
  playbackState: PlaybackState;
  transportReadoutTempoRef: RefObject<HTMLElement | null>;
  transportReadoutBarRef: RefObject<HTMLElement | null>;
  transportReadoutValueRef: RefObject<HTMLElement | null>;
  onToggleTopMenu: (menuKey: "file") => void;
  onTopMenuAction: (action: () => void) => void;
  onCreateSong: () => void;
  onCreateSongFromTemplate: () => void;
  onOpenProject: () => void;
  /** Open a session by known `.ltsession` path (FILE > "Abrir reciente"). */
  onOpenRecentSession: (sessionFilePath: string) => void;
  /** Android: opens the in-app sessions modal (create by name / open from
   * list) that replaces the dialog-based New/Open/Import menu entries. */
  onOpenMobileSessions: () => void;
  onImportSong: () => void;
  onImportSession: () => void;
  onExportSession: () => void;
  /** Abre el panel de nube (conectar cuenta y gestionar lo subido). */
  onOpenCloud: () => void;
  onImportExternalProject: () => void;
  onSaveProject: () => void;
  onSaveProjectAs: () => void;
  onSaveAsTemplate: () => void;
  onStopTransport: () => void;
  /** Dispara la MISMA accion que el atajo, por id: deshacer y rehacer no
   * pueden hacer una cosa con el teclado y otra con el dedo. */
  runShortcutAction: (action: "edit.undo" | "edit.redo") => void;
  onPlayTransport: () => void;
  onPauseTransport: () => void;
  vampBetweenSongs?: boolean;
  onVampBetweenSongsChange?: (enabled: boolean) => void;
  onNextSong: () => void;
  onPreviousSong: () => void;
  metronomeEnabled: boolean;
  onToggleMetronome: () => void;
  metronomeButtonRef?: React.Ref<HTMLButtonElement>;
  onOpenMetronome: () => void;
  isMetronomePopoverOpen: boolean;
  voiceGuideEnabled: boolean;
  onToggleVoiceGuide: () => void;
  voiceGuideButtonRef?: React.Ref<HTMLButtonElement>;
  onOpenVoiceGuide: () => void;
  isVoiceGuidePopoverOpen: boolean;
  padEnabled: boolean;
  padButtonRef?: React.Ref<HTMLButtonElement>;
  onTogglePads: () => void;
  onOpenPads: () => void;
  isPadsPopoverOpen: boolean;
  /** Botón «Ritmo» (plan drum-loops), junto a Pads. */
  rhythmButton?: ReactNode;
  onTempoDraftChange: (nextTempoDraft: string) => void;
  onTempoDraftFocus?: () => void;
  onTapTempo: () => void;
  onTempoCommit: () => void;
  onTimeSignatureDraftChange: (nextSignatureDraft: string) => void;
  onTimeSignatureCommit: () => void;
  midiLearnMode: string | null;
  onMidiLearnTarget: (controlKey: string) => void;
};

export function TimelineTopbar({
  openTopMenu,
  menuBarRef,
  canPersistProject,
  isProjectEmpty,
  tempoDraft,
  timeSignatureDraft,
  tempoSourceLabel,
  displayedBpm,
  displayedTimeSignature,
  musicalPositionLabel,
  readoutPositionSecondsLabel,
  playbackState,
  transportReadoutTempoRef,
  transportReadoutBarRef,
  transportReadoutValueRef,
  onToggleTopMenu,
  onTopMenuAction,
  onCreateSong,
  onCreateSongFromTemplate,
  onOpenProject,
  onOpenRecentSession,
  onOpenMobileSessions,
  onImportSong,
  onImportSession,
  onExportSession,
  onOpenCloud,
  onImportExternalProject,
  onSaveProject,
  onSaveProjectAs,
  onSaveAsTemplate,
  onStopTransport,
  runShortcutAction,
  onPlayTransport,
  onPauseTransport,
  vampBetweenSongs = false,
  onVampBetweenSongsChange,
  onNextSong,
  onPreviousSong,
  metronomeEnabled,
  onToggleMetronome,
  metronomeButtonRef,
  onOpenMetronome,
  isMetronomePopoverOpen,
  voiceGuideEnabled,
  onToggleVoiceGuide,
  voiceGuideButtonRef,
  onOpenVoiceGuide,
  isVoiceGuidePopoverOpen,
  padEnabled,
  padButtonRef,
  onTogglePads,
  onOpenPads,
  isPadsPopoverOpen,
  rhythmButton,
  onTempoDraftChange,
  onTempoDraftFocus,
  onTapTempo,
  onTempoCommit,
  onTimeSignatureDraftChange,
  onTimeSignatureCommit,
  midiLearnMode,
  onMidiLearnTarget,
}: TimelineTopbarProps) {
  const { t } = useTranslation();
  // Redundancy backup following its main: transport buttons locked.
  const transportGuard = useTransportGuard();
  const lockedClass = transportGuard.locked ? " is-redundancy-locked" : "";
  const { canEdit, canUseFiles } = useNetworkPermissions();
  // Narrow selectors: the topbar only needs the base tempo and whether a
  // project is loaded, so unrelated mutations of `song` no longer re-render it.
  const fallbackBpm = useSongStore((state) => getSongBaseBpm(state.song));
  const hasSong = useSongStore((state) => state.song !== null);
  const playbackStateLabel = t(`transport.playbackState.${playbackState}`);
  // Reproducir y pausa se encienden como el resto de la barra (`is-active`):
  // encendido = ese es el estado en el que estas. El estado sale del snapshot
  // que ya llega por props; aqui no se guarda nada.
  const isPlaying = playbackState === "playing";
  const isPaused = playbackState === "paused";
  const learnModeActive = midiLearnMode !== null;
  const canOpenFileMenu = canPersistProject && canUseFiles;
  // Recents live in localStorage; re-read on every FILE-menu open so sessions
  // opened during this run show up without a reload.
  const [recentSessions, setRecentSessions] = useState<RecentSessionEntry[]>(
    [],
  );
  useEffect(() => {
    setRecentSessions(openTopMenu === "file" ? loadRecentSessions() : []);
  }, [openTopMenu]);

  const handleTempoKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Enter") {
      return;
    }

    event.currentTarget.blur();
  };

  return (
    <header
      className={isProjectEmpty ? "lt-topbar is-project-empty" : "lt-topbar"}
    >
      <div className="lt-topbar-menu-row">
        {!isMobileApp ? <NavigationToggle /> : null}
        <div className="lt-brand">
          <span className="lt-brand-title">LIBRETRACKS</span>
        </div>

        {/* Android: no FILE menu here — its two mobile entries (Sessions…,
            Save) live in the side nav rail instead, so the transport strip
            gets the full width on narrow phone screens. */}
        {!isMobileApp ? (
        <nav className="lt-menu-bar" data-lt-tour={TOUR_TARGETS.topbarFileMenu} aria-label={t("timelineTopbar.mainMenu")} ref={menuBarRef}>
          <div className={`lt-top-menu ${openTopMenu === "file" ? "is-open" : ""}`}>
            <button
              type="button"
              className="lt-top-menu-trigger"
              aria-haspopup="menu"
              aria-expanded={canOpenFileMenu && openTopMenu === "file"}
              disabled={!canOpenFileMenu}
              onClick={() => {
                if (!canOpenFileMenu) {
                  return;
                }
                onToggleTopMenu("file");
              }}
            >
              <span className="lt-button-label">{t("timelineTopbar.fileMenu")}</span>
              <span className="material-symbols-outlined" aria-hidden="true">arrow_drop_down</span>
            </button>

            {canOpenFileMenu && openTopMenu === "file" && isMobileApp ? (
              <div className="lt-top-menu-dropdown" role="menu" aria-label={t("timelineTopbar.fileMenu")}>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(onOpenMobileSessions)}
                >
                  <span>
                    {t("timelineTopbar.mobileSessions", {
                      defaultValue: "Sesiones…",
                    })}
                  </span>
                </button>
                <div className="lt-top-menu-separator" aria-hidden="true" />
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject}
                  onClick={() => onTopMenuAction(onSaveProject)}
                >
                  <span>{t("timelineTopbar.save")}</span>
                </button>
              </div>
            ) : null}
            {canOpenFileMenu && openTopMenu === "file" && !isMobileApp ? (
              <div className="lt-top-menu-dropdown" role="menu" aria-label={t("timelineTopbar.fileMenu")}>
                {/* Por categorias: proyecto, guardar, importar, exportar y
                    herramientas; salir al final, aparte. */}
                <div className="lt-top-menu-section" role="presentation">
                  {t("timelineTopbar.groups.project", { defaultValue: "Proyecto" })}
                </div>
                <MidiMappable target="action:create_song">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:create_song");
                      return;
                    }
                    onTopMenuAction(onCreateSong);
                  }}
                >
                  <span>{t("timelineTopbar.newProject")}</span>
                </button>
                </MidiMappable>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(onCreateSongFromTemplate)}
                >
                  <span>
                    {t("timelineTopbar.newFromTemplate", {
                      defaultValue: "Nuevo desde plantilla…",
                    })}
                  </span>
                </button>
                <MidiMappable target="action:open_project">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:open_project");
                      return;
                    }
                    onTopMenuAction(onOpenProject);
                  }}
                >
                  <span>{t("timelineTopbar.open")}</span>
                </button>
                </MidiMappable>
                <div className="lt-top-menu-subwrap">
                  <button
                    type="button"
                    role="menuitem"
                    aria-haspopup="menu"
                    disabled={recentSessions.length === 0}
                  >
                    <span>
                      {t("timelineTopbar.openRecent", {
                        defaultValue: "Abrir reciente",
                      })}
                    </span>
                    <span
                      className="material-symbols-outlined"
                      aria-hidden="true"
                    >
                      arrow_right
                    </span>
                  </button>
                  {recentSessions.length > 0 ? (
                    <div
                      className="lt-top-menu-dropdown lt-top-menu-submenu"
                      role="menu"
                      aria-label={t("timelineTopbar.openRecent", {
                        defaultValue: "Abrir reciente",
                      })}
                    >
                      {recentSessions.map((entry) => (
                        <button
                          key={entry.path}
                          type="button"
                          role="menuitem"
                          title={entry.path}
                          onClick={() =>
                            onTopMenuAction(() =>
                              onOpenRecentSession(entry.path),
                            )
                          }
                        >
                          <span>{entry.name}</span>
                        </button>
                      ))}
                      <div
                        className="lt-top-menu-separator"
                        aria-hidden="true"
                      />
                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          clearRecentSessions();
                          setRecentSessions([]);
                        }}
                      >
                        <span>
                          {t("timelineTopbar.clearRecentSessions", {
                            defaultValue: "Limpiar lista",
                          })}
                        </span>
                      </button>
                    </div>
                  ) : null}
                </div>
                <div className="lt-top-menu-separator" aria-hidden="true" />
                <div className="lt-top-menu-section" role="presentation">
                  {t("timelineTopbar.groups.save", { defaultValue: "Guardar" })}
                </div>
                <MidiMappable target="action:save_project">
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject && !learnModeActive}
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:save_project");
                      return;
                    }
                    onTopMenuAction(onSaveProject);
                  }}
                >
                  <span>{t("timelineTopbar.save")}</span>
                  <span className="lt-top-menu-shortcut">Ctrl+S</span>
                </button>
                </MidiMappable>
                <MidiMappable target="action:save_project_as">
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject && !learnModeActive}
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:save_project_as");
                      return;
                    }
                    onTopMenuAction(onSaveProjectAs);
                  }}
                >
                  <span>{t("timelineTopbar.saveAs")}</span>
                  <span className="lt-top-menu-shortcut">Ctrl+Shift+S</span>
                </button>
                </MidiMappable>
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject && !learnModeActive}
                  onClick={() => onTopMenuAction(onSaveAsTemplate)}
                >
                  <span>
                    {t("timelineTopbar.saveAsTemplate", {
                      defaultValue: "Guardar como plantilla…",
                    })}
                  </span>
                </button>
                <div className="lt-top-menu-separator" aria-hidden="true" />
                <TopMenuSubmenu label={t("timelineTopbar.groups.import", { defaultValue: "Importar" })}>
                <MidiMappable target="action:open_project">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:open_project");
                      return;
                    }
                    onTopMenuAction(onImportSong);
                  }}
                >
                  <span>{t("timelineTopbar.importSong")}</span>
                </button>
                </MidiMappable>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(onImportSession)}
                >
                  <span>
                    {t("timelineTopbar.importSession", {
                      defaultValue: "Importar sesión…",
                    })}
                  </span>
                </button>
                <MidiMappable target="action:open_project">
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    if (learnModeActive) {
                      onMidiLearnTarget("action:open_project");
                      return;
                    }
                    onTopMenuAction(onImportExternalProject);
                  }}
                >
                  <span>{t("timelineTopbar.importExternalProject")}</span>
                </button>
                </MidiMappable>
                <PlanImportMenuItem onAfter={() => onTopMenuAction(() => {})} />
                </TopMenuSubmenu>
                <TopMenuSubmenu label={t("timelineTopbar.groups.export", { defaultValue: "Exportar" })}>
                <button
                  type="button"
                  role="menuitem"
                  disabled={(!canPersistProject && !learnModeActive) || referenceBlockedNow("export_session_package")}
                  onClick={() => onTopMenuAction(onExportSession)}
                >
                  <span>
                    {t("timelineTopbar.exportSession", {
                      defaultValue: "Exportar sesión…",
                    })}
                  </span>
                </button>
                {!isMobileApp ? (
                  <button
                    type="button"
                    role="menuitem"
                    disabled={!canPersistProject || referenceBlockedNow("export_reference_session")}
                    onClick={() =>
                      onTopMenuAction(() => useReferenceExportStore.getState().open({ kind: "session" }))
                    }
                  >
                    <span>{t("reference.menuEntry")}</span>
                  </button>
                ) : null}
                <button type="button" role="menuitem" disabled={!canPersistProject || referenceBlockedNow("render_song_audio")}
                  onClick={() => onTopMenuAction(() => openRenderSong({ regionId: "", regionName: "" }))}>
                  <span>{t("transport.renderModal.renderSession")}</span>
                </button>
                {/* Sin `disabled`: conectar la cuenta y revisar lo ya subido
                    tiene sentido aunque no haya proyecto abierto. */}
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(onOpenCloud)}
                >
                  <span>
                    {t("timelineTopbar.cloud", {
                      defaultValue: "Nube…",
                    })}
                  </span>
                </button>
                </TopMenuSubmenu>
                <TopMenuSubmenu label={t("timelineTopbar.groups.tools", { defaultValue: "Herramientas" })}>
                {/* Whole-setlist action, so it lives here and not only in each
                    song's menu, where it read as "this song". */}
                {/* Escritorio: importar no copia el audio, así que una sesión
                    puede depender de un disco externo. Móvil copia o elige
                    en Ajustes. */}
                {!isMobileApp ? (
                  <button
                    type="button"
                    role="menuitem"
                    disabled={!canPersistProject}
                    onClick={() => onTopMenuAction(openCollectFiles)}
                  >
                    <span>
                      {t("timelineTopbar.collectFiles", {
                        defaultValue: "Recopilar archivos en la sesión…",
                      })}
                    </span>
                  </button>
                ) : null}
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject}
                  onClick={() => onTopMenuAction(openLevelSongs)}
                >
                  <span>{t("transport.menu.levelSongs")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject}
                  onClick={() => onTopMenuAction(() => openApplyCuesToAll())}
                >
                  <span>{t("cues.apply.menuAll")}</span>
                </button>
                {FEATURE_FLAGS.songAnalysis ? (
                  <button
                    type="button"
                    role="menuitem"
                    disabled={!canPersistProject}
                    onClick={() => onTopMenuAction(openBatchSongAnalysis)}
                  >
                    <span>{t("transport.songAnalysis.batch.menu")}</span>
                  </button>
                ) : null}
                {/* Scenes belong to the session, not to the automation lane:
                    they are triggered by hand too (plan live-scenes). */}
                <button
                  type="button"
                  role="menuitem"
                  disabled={!canPersistProject}
                  onClick={() => onTopMenuAction(openMixSceneEditor)}
                >
                  <span>{t("transport.menu.mixScenes")}</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(() => useTimelineUIStore.getState().setFocusMode(true))}
                >
                  <span>{t("timelineTopbar.hideBars")}</span>
                </button>
                </TopMenuSubmenu>
                <div className="lt-top-menu-separator" aria-hidden="true" />
                {/* Salir desde ARCHIVO: guarda, avisa de que esta guardado y
                    cierra. Es lo que se espera de una app de escritorio; la X
                    sola no dice si el trabajo se ha guardado. */}
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => onTopMenuAction(requestAppClose)}
                >
                  <span>{t("timelineTopbar.exit")}</span>
                </button>
              </div>
            ) : null}
          </div>
        </nav>
        ) : null}

        {/* Phone: the video output's two icons sit in this row, next to the
            meter. Floating below the bar (the desktop's slot) they covered
            the toolbar's Master/Region buttons (plan video-mobile, paso 10). */}
        {isMobileApp ? <VideoOutputBadge /> : null}
        <ResourceMeter />
      </div>

      <div className="lt-topbar-main-row">
        <div className="lt-transport">
          {isMobileApp ? <NavigationToggle /> : null}
          <label className="lt-bpm-control" data-lt-tour={TOUR_TARGETS.topbarTempo}>
            <span>{t("timelineTopbar.bpmLabel")}</span>
            <input
              aria-label={t("timelineTopbar.songBpmAria")}
              disabled={!hasSong || !canEdit}
              className="lt-tempo-input"
              // Texto con teclado decimal, no `type="number"`: ese deja meter
              // "e" y, a medias, da un valor vacio que el commit leia como 0.
              // Filtrado al teclear (ver tempoFieldInput.ts); sin `step`, el
              // tempo no se cuantiza (130.55 llega tal cual).
              type="text"
              inputMode="decimal"
              autoComplete="off"
              value={tempoDraft}
              onPointerDown={(event) => {
                if (!learnModeActive) {
                  return;
                }

                event.preventDefault();
                event.stopPropagation();
                onMidiLearnTarget("param:tempo");
              }}
              onFocus={onTempoDraftFocus}
              onChange={(event) =>
                onTempoDraftChange(sanitizeBpmDraft(event.target.value))
              }
              onBlur={onTempoCommit}
              onKeyDown={handleTempoKeyDown}
            />
            <small>{tempoSourceLabel}</small>
          </label>

          <MidiMappable target="param:tempo">
          <button
            type="button"
            className="lt-tap-tempo-button"
            aria-label={t("timelineTopbar.tapTempo")}
            disabled={!canEdit || (!hasSong && !learnModeActive)}
            onClick={() => {
              if (learnModeActive) {
                onMidiLearnTarget("param:tempo");
                return;
              }

              onTapTempo();
            }}
          >
            <span className="material-symbols-outlined" aria-hidden="true">touch_app</span>
            <span>{t("timelineTopbar.tapTempoShort")}</span>
          </button>
          </MidiMappable>

          <label className="lt-bpm-control" data-lt-tour={TOUR_TARGETS.topbarTimeSignature}>
            <span>{t("timelineTopbar.timeSignatureLabel")}</span>
            <input
              aria-label={t("timelineTopbar.songTimeSignatureAria")}
              disabled={!hasSong || !canEdit}
              type="text"
              value={timeSignatureDraft}
              onChange={(event) =>
                onTimeSignatureDraftChange(
                  sanitizeTimeSignatureDraft(event.target.value),
                )
              }
              onBlur={onTimeSignatureCommit}
              onKeyDown={handleTempoKeyDown}
            />
            <small>{displayedTimeSignature}</small>
          </label>

          {/* Deshacer y rehacer, aparte del transporte. Sin teclado eran
              inalcanzables, y pegados a "reproducir" un dedo torpe deshace
              cuando queria sonar. */}
          <NetworkControls permission="edit"><div className="lt-topbar-history">
            <button
              type="button"
              aria-label={t("timelineTopbar.undo", { defaultValue: "Deshacer" })}
              title={t("timelineTopbar.undo", { defaultValue: "Deshacer" })}
              disabled={isProjectEmpty}
              onClick={() => runShortcutAction("edit.undo")}
            >
              <span className="material-symbols-outlined">undo</span>
            </button>
            <button
              type="button"
              aria-label={t("timelineTopbar.redo", { defaultValue: "Rehacer" })}
              title={t("timelineTopbar.redo", { defaultValue: "Rehacer" })}
              disabled={isProjectEmpty}
              onClick={() => runShortcutAction("edit.redo")}
            >
              <span className="material-symbols-outlined">redo</span>
            </button>
          </div>

          </NetworkControls>
          <NetworkControls permission="control">
          <div className="lt-transport-buttons" data-lt-tour={TOUR_TARGETS.topbarTransport}>
            <MidiMappable target="action:previous_song">
            <button
              type="button"
              aria-label={t("timelineTopbar.previous")}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={() => {
                if (learnModeActive) {
                  onMidiLearnTarget("action:previous_song");
                  return;
                }

                onPreviousSong();
              }}
            >
              <span className="material-symbols-outlined">skip_previous</span>
            </button>
            </MidiMappable>
            <MidiMappable target="action:stop">
            <button
              type="button"
              aria-label={t("timelineTopbar.stop")}
              className={lockedClass.trim() || undefined}
              aria-disabled={transportGuard.locked || undefined}
              title={transportGuard.lockTitle}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={() => {
                if (learnModeActive) {
                  onMidiLearnTarget("action:stop");
                  return;
                }

                transportGuard.guard(onStopTransport)();
              }}
            >
              <span className="material-symbols-outlined">stop</span>
            </button>
            </MidiMappable>
            <FadeStopButton
              className="lt-fade-stop"
              isProjectEmpty={isProjectEmpty}
              learnModeActive={learnModeActive}
              onMidiLearnTarget={onMidiLearnTarget}
            />
            <MidiMappable target="action:play">
            <button
              type="button"
              aria-label={t("timelineTopbar.play")}
              className={(isPlaying ? "is-play is-active" : "is-play") + lockedClass}
              aria-disabled={transportGuard.locked || undefined}
              title={transportGuard.lockTitle}
              aria-pressed={isPlaying}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={() => {
                if (learnModeActive) {
                  onMidiLearnTarget("action:play");
                  return;
                }

                transportGuard.guard(onPlayTransport)();
              }}
            >
              <span className="material-symbols-outlined">play_arrow</span>
            </button>
            </MidiMappable>
            <MidiMappable target="action:pause">
            <button
              type="button"
              aria-label={t("timelineTopbar.pause")}
              className={(isPaused ? "is-active" : "") + lockedClass || undefined}
              aria-disabled={transportGuard.locked || undefined}
              title={transportGuard.lockTitle}
              aria-pressed={isPaused}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={() => {
                if (learnModeActive) {
                  onMidiLearnTarget("action:pause");
                  return;
                }

                transportGuard.guard(onPauseTransport)();
              }}
            >
              <span className="material-symbols-outlined">pause</span>
            </button>
            </MidiMappable>
            {onVampBetweenSongsChange ? (
              <SongGapVampButton enabled={vampBetweenSongs} onChange={onVampBetweenSongsChange} />
            ) : null}
            <NetworkControls permission="edit">
            <div className="lt-topbar-split" data-lt-tour={TOUR_TARGETS.topbarMetronome}>
              <MidiMappable target="action:toggle_metronome">
              <button
                type="button"
                ref={metronomeButtonRef}
                aria-label={t("timelineTopbar.metronome")}
                title={t("timelineTopbar.metronome")}
                className={
                  metronomeEnabled
                    ? "is-active is-toggle lt-split-main"
                    : "is-toggle lt-split-main"
                }
                disabled={isProjectEmpty && !learnModeActive}
                onClick={() => {
                  if (learnModeActive) {
                    onMidiLearnTarget("action:toggle_metronome");
                    return;
                  }

                  onToggleMetronome();
                }}
              >
                <span className="material-symbols-outlined">music_note</span>
                <span className="lt-button-label">
                  {t("timelineTopbar.click")}
                </span>
              </button>
              </MidiMappable>
              <button
                type="button"
                className={
                  isMetronomePopoverOpen
                    ? "is-toggle lt-split-caret is-open"
                    : "is-toggle lt-split-caret"
                }
                aria-label={t("timelineTopbar.metronomeSettings", {
                  defaultValue: "Ajustes del metrónomo",
                })}
                aria-expanded={isMetronomePopoverOpen}
                disabled={isProjectEmpty && !learnModeActive}
                onClick={onOpenMetronome}
              >
                <span className="material-symbols-outlined">
                  {isMetronomePopoverOpen ? "arrow_drop_up" : "arrow_drop_down"}
                </span>
              </button>
            </div>
            <div className="lt-topbar-split" data-lt-tour={TOUR_TARGETS.topbarVoiceGuide}>
              <MidiMappable target="action:toggle_voice_guide">
              <button
                type="button"
                ref={voiceGuideButtonRef}
                aria-label={t("timelineTopbar.voiceGuide")}
                title={t("timelineTopbar.voiceGuide")}
                className={
                  voiceGuideEnabled
                    ? "is-active is-toggle lt-split-main"
                    : "is-toggle lt-split-main"
                }
                disabled={isProjectEmpty && !learnModeActive}
                onClick={() => {
                  if (learnModeActive) {
                    onMidiLearnTarget("action:toggle_voice_guide");
                    return;
                  }

                  onToggleVoiceGuide();
                }}
              >
                <span className="material-symbols-outlined">campaign</span>
                <span className="lt-button-label">
                  {t("timelineTopbar.guide")}
                </span>
              </button>
              </MidiMappable>
              <button
                type="button"
                className={
                  isVoiceGuidePopoverOpen
                    ? "is-toggle lt-split-caret is-open"
                    : "is-toggle lt-split-caret"
                }
                aria-label={t("timelineTopbar.voiceGuideSettings", {
                  defaultValue: "Ajustes de la voz guía",
                })}
                aria-expanded={isVoiceGuidePopoverOpen}
                disabled={isProjectEmpty && !learnModeActive}
                onClick={onOpenVoiceGuide}
              >
                <span className="material-symbols-outlined">
                  {isVoiceGuidePopoverOpen ? "arrow_drop_up" : "arrow_drop_down"}
                </span>
              </button>
            </div>
            <div className="lt-topbar-split" data-lt-tour={TOUR_TARGETS.topbarPads}>
              <MidiMappable target="action:toggle_pads">
              <button
                type="button"
                ref={padButtonRef}
                aria-label={t("timelineTopbar.pads")}
                title={t("timelineTopbar.pads")}
                className={
                  padEnabled
                    ? "is-active is-toggle lt-split-main"
                    : "is-toggle lt-split-main"
                }
                disabled={isProjectEmpty && !learnModeActive}
                onClick={() => {
                  if (learnModeActive) {
                    onMidiLearnTarget("action:toggle_pads");
                    return;
                  }

                  onTogglePads();
                }}
              >
                <span className="material-symbols-outlined">graphic_eq</span>
                <span className="lt-button-label">{t("timelineTopbar.pads")}</span>
              </button>
              </MidiMappable>
              <button
                type="button"
                className={
                  isPadsPopoverOpen
                    ? "is-toggle lt-split-caret is-open"
                    : "is-toggle lt-split-caret"
                }
                aria-label={t("timelineTopbar.padsSettings", {
                  defaultValue: "Ajustes de los pads",
                })}
                aria-expanded={isPadsPopoverOpen}
                disabled={isProjectEmpty && !learnModeActive}
                onClick={onOpenPads}
              >
                <span className="material-symbols-outlined">
                  {isPadsPopoverOpen ? "arrow_drop_up" : "arrow_drop_down"}
                </span>
              </button>
            </div>
            {rhythmButton}
            </NetworkControls>
            <MidiMappable target="action:next_song">
            <button
              type="button"
              aria-label={t("timelineTopbar.next")}
              disabled={isProjectEmpty && !learnModeActive}
              onClick={() => {
                if (learnModeActive) {
                  onMidiLearnTarget("action:next_song");
                  return;
                }

                onNextSong();
              }}
            >
              <span className="material-symbols-outlined">skip_next</span>
            </button>
            </MidiMappable>
          </div>
          <ScrollHint />

          </NetworkControls>
          <div className="lt-transport-readout">
            <div className="lt-readout-block is-tempo">
              <span>{t("timelineTopbar.tempoReadout")}</span>
              <strong ref={transportReadoutTempoRef}>{`${(Number.isFinite(displayedBpm) ? displayedBpm : fallbackBpm).toFixed(2)} BPM`}</strong>
            </div>
            <div className="lt-readout-block is-signature">
              <span>{t("timelineTopbar.timeSignatureLabel")}</span>
              <strong>{displayedTimeSignature}</strong>
            </div>
            <div className="lt-readout-block">
              <span>{t("timelineTopbar.barReadout")}</span>
              <strong ref={transportReadoutBarRef}>{musicalPositionLabel}</strong>
            </div>
            <div className="lt-readout-block is-timecode">
              <span>{t("timelineTopbar.timecodeReadout")}</span>
              <strong ref={transportReadoutValueRef}>{readoutPositionSecondsLabel}</strong>
            </div>
            <span className={`transport-pill is-${playbackState}`}>{playbackStateLabel}</span>
          </div>
          <DeviceStatusSlot>
            <AudioDeviceStatusBadge />
            <MidiDeviceStatusBadge />
            <NetworkSessionBadge />
            <RedundancyBadge />
            <LyricsStatusPill />
            {isMobileApp ? null : <VideoOutputBadge />}
          </DeviceStatusSlot>
        </div>
      </div>
    </header>
  );
}
