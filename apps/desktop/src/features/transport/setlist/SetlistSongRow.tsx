import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent as ReactDragEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { FEATURE_FLAGS } from "@libretracks/shared/featureFlags";
import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import type { AppSettings } from "@libretracks/shared/models";

import { createEmptySong, isMobileApp } from "../desktopApi";
import { openLevelSongs } from "../levelSongs/levelSongsStore";
import { SongGapVampToggle } from "../live/SongGapVampToggle";
import { useLiveProgressBars } from "../live/useLiveProgressBars";
import type { SongViewBindings } from "../songs/songViewBindings";
import { useSongReorder } from "../songs/useSongReorder";
import { NewSongTemplateMenu } from "../templates/NewSongTemplateMenu";
import { useTouchContextMenu } from "../timeline/useTouchContextMenu";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";
import { activateSetlistSong } from "./setlistActivation";
import { SetlistSongTile, type SetlistSongTileActions } from "./SetlistSongTile";
import type { SetlistLayoutClass } from "./useSetlistLayout";
import { crossfadeLinkSuffix, formatCrossfadeSeconds } from "../crossfade/crossfadeWindows";
import { SetlistJunctionMenu } from "../crossfade/SetlistJunctionMenu";

export type SetlistDragPreview = {
  targetRegionId: string | null;
  count: number;
  isPackage: boolean;
} | null;

type SetlistSongRowProps = Pick<
  SongViewBindings,
  | "regions"
  | "selectedRegionId"
  | "activeRegionId"
  | "pendingRegionId"
  | "bpmByRegion"
  | "onSelectRegion"
  | "onCueSong"
  | "onPlaySong"
  | "onSongContextMenu"
  | "onReorderSong"
  | "onDropOsFilesIntoSong"
  | "onDropLibraryAssetsIntoSong"
  | "onSnapshotApplied"
  | "onImportSongPackageFromDialog"
  | "onImportSongPackageFromOsFile"
> & {
  layout: SetlistLayoutClass;
  positionSecondsRef: { readonly current: number };
  dragPreview?: SetlistDragPreview;
  transitionMode: AppSettings["songTransitionMode"];
  onTransitionModeChange: (mode: AppSettings["songTransitionMode"]) => void;
  vampBetweenSongs?: boolean;
  onVampBetweenSongsChange?: (enabled: boolean) => void;
  /** Crossfade global (Ajustes): lo que propone el menú de una unión. */
  defaultCrossfadeSeconds?: number;
  /** Edit mode: menus always visible, «+» highlighted, «Level songs». */
  editing?: boolean;
};

const NO_FILL = { current: null };

function prefersReducedMotion() {
  try {
    return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  } catch {
    return false;
  }
}

/**
 * The setlist: one card per song in timeline order, plus «+». A horizontal
 * row in `wide`/`medium` and a vertical column with its own scroll in
 * `short`. Tapping a card selects (and, stopped, cues) the song; a double
 * tap or ▶ plays it with the global transition; the menu is the DAW's own
 * song menu (`onSongContextMenu`).
 *
 * The sounding card's progress bar is written by a rAF loop from
 * `positionSecondsRef`; the playhead never re-renders this row.
 */
function SetlistSongRowComponent({
  regions,
  selectedRegionId,
  activeRegionId,
  pendingRegionId,
  bpmByRegion,
  onSelectRegion,
  onCueSong,
  onPlaySong,
  onSongContextMenu,
  onReorderSong,
  onDropOsFilesIntoSong,
  onDropLibraryAssetsIntoSong,
  onSnapshotApplied,
  onImportSongPackageFromDialog,
  onImportSongPackageFromOsFile,
  layout,
  positionSecondsRef,
  dragPreview = null,
  transitionMode,
  onTransitionModeChange,
  vampBetweenSongs,
  onVampBetweenSongsChange,
  defaultCrossfadeSeconds = 0,
  editing = false,
}: SetlistSongRowProps) {
  const { t } = useTranslation();
  const { canControl, canUseFiles } = useNetworkPermissions();
  const listRef = useRef<HTMLDivElement | null>(null);
  const progressFillRef = useRef<HTMLSpanElement | null>(null);
  // La unión cuyo menú está abierto: el id de su canción ENTRANTE.
  const [junctionIncomingId, setJunctionIncomingId] = useState<string | null>(null);
  const junctionAnchorRef = useRef<HTMLButtonElement | null>(null);
  const closeJunctionMenu = useCallback(() => setJunctionIncomingId(null), []);
  const regionIds = useMemo(() => regions.map((region) => region.id), [regions]);
  const songReorder = useSongReorder({
    itemIds: regionIds,
    containerRef: listRef,
    onReorder: canControl ? onReorderSong : undefined,
  });
  const touchMenu = useTouchContextMenu();

  const activeRegion = regions.find((region) => region.id === activeRegionId) ?? null;
  useLiveProgressBars({
    positionSecondsRef,
    markerStartSeconds: null,
    markerEndSeconds: null,
    regionStartSeconds: activeRegion?.startSeconds ?? null,
    regionEndSeconds: activeRegion?.endSeconds ?? null,
    markerFillRef: NO_FILL,
    songFillRef: progressFillRef,
  });

  const actions = useMemo<SetlistSongTileActions>(
    () => ({
      onActivate: (regionId) =>
        activateSetlistSong(regionId, { canControl, onSelectRegion, onCueSong }),
      onPlaySong,
      onSongContextMenu,
      onDropOsFilesIntoSong,
      onDropLibraryAssetsIntoSong,
      reorderHandleProps: songReorder.enabled ? songReorder.handleProps : undefined,
      reorderSurfaceProps: songReorder.enabled ? songReorder.surfaceProps : undefined,
    }),
    [
      onCueSong,
      canControl,
      onDropLibraryAssetsIntoSong,
      onDropOsFilesIntoSong,
      onPlaySong,
      onSelectRegion,
      onSongContextMenu,
      songReorder.enabled,
      songReorder.handleProps,
      songReorder.surfaceProps,
    ],
  );

  // The selected card comes into view when the song changes (keyboard,
  // remote, next/previous song), without animation if the user asked so.
  useEffect(() => {
    if (!selectedRegionId) return;
    const tile = Array.from(
      listRef.current?.querySelectorAll<HTMLElement>(".lt-setlist-song-tile") ?? [],
    ).find((element) => element.dataset.regionId === selectedRegionId);
    tile?.scrollIntoView?.({
      block: "nearest",
      inline: "nearest",
      behavior: prefersReducedMotion() ? "auto" : "smooth",
    });
  }, [selectedRegionId]);

  const handleAddSong = useCallback(
    async (template?: string) => {
      try {
        onSnapshotApplied(await createEmptySong(undefined, template));
      } catch {
        // Same as Compacta: a failed create must not crash the view.
      }
    },
    [onSnapshotApplied],
  );

  // A .ltpkg dropped anywhere over the row is a new song at the end.
  const handleRowDrop = useCallback(
    (event: ReactDragEvent<HTMLDivElement>) => {
      const packageFile = Array.from(event.dataTransfer.files ?? []).find((file) =>
        /\.ltpkg$/i.test(file.name),
      );
      if (!packageFile) return;
      event.preventDefault();
      onImportSongPackageFromOsFile(packageFile);
    },
    [onImportSongPackageFromOsFile],
  );

  const transitionIcon = transitionMode === "fade_out" ? "trending_down" : "arrow_forward";
  const transitionLabel =
    transitionMode === "fade_out" ? t("liveView.fadeOut") : t("liveView.cleanCut");
  // Playback's strip at every size; `short` only makes the cards compact.
  const isVertical = false;

  return (
    <>
    <div
      ref={listRef}
      className={`lt-setlist-songs is-${layout}${isVertical ? " is-vertical" : " is-horizontal"}${dragPreview?.isPackage ? " is-package-drag" : ""}${editing ? " is-editing" : ""}`}
      data-lt-tour={TOUR_TARGETS.setlistSongs}
      role="list"
      aria-label={t("setlistView.songs.label")}
      onDragOver={(event) => event.preventDefault()}
      onDrop={canUseFiles ? handleRowDrop : undefined}
      onPointerDownCapture={isMobileApp ? touchMenu.begin : undefined}
      onPointerMoveCapture={isMobileApp ? touchMenu.move : undefined}
      onPointerUpCapture={isMobileApp ? touchMenu.cancel : undefined}
      onPointerCancelCapture={isMobileApp ? touchMenu.cancel : undefined}
      onClickCapture={
        isMobileApp
          ? (event) => {
              // The finger lifted after a long-press menu: not a tap.
              if (touchMenu.consumeTriggered()) {
                event.stopPropagation();
                event.preventDefault();
              }
            }
          : undefined
      }
    >
      {regions.map((region, index) => {
        // Dentro de un medley no hay pausa ni vamp: el enlace lo dice en vez
        // de la flecha de transición.
        const previous = index > 0 ? regions[index - 1] : undefined;
        const medleyLink = previous?.flowsIntoNext ? previous.medley : null;
        const transitionTitle = medleyLink
          ? `${t("transport.medley.badge", { name: medleyLink })} · ${t("transport.medley.flowsAria")}${crossfadeLinkSuffix(t, region)}`
          : t("setlistView.songs.transitionTitle", { mode: transitionLabel });
        const crossfadeSeconds = medleyLink ? region.crossfadeSeconds ?? 0 : 0;
        return (
        <Fragment key={region.id}>
          {index > 0 && !isVertical ? (
            <button
              type="button"
              className={`lt-setlist-transition${crossfadeSeconds > 0 ? " is-crossfade" : medleyLink ? " is-medley" : vampBetweenSongs ? " has-vamp" : ""}${junctionIncomingId === region.id ? " is-open" : ""}`}
              disabled={!canControl}
              aria-label={transitionTitle}
              aria-expanded={junctionIncomingId === region.id}
              title={transitionTitle}
              onClick={(event) => {
                junctionAnchorRef.current = event.currentTarget;
                setJunctionIncomingId((open) => (open === region.id ? null : region.id));
              }}
            >
              <span className="material-symbols-outlined" aria-hidden="true">
                {crossfadeSeconds > 0 ? "join_inner" : medleyLink ? "link" : transitionIcon}
              </span>
              {crossfadeSeconds > 0 ? (
                <span className="lt-setlist-transition-seconds">
                  {formatCrossfadeSeconds(crossfadeSeconds)}s
                </span>
              ) : null}
              {vampBetweenSongs && !medleyLink ? (
                <span className="material-symbols-outlined" aria-hidden="true">
                  all_inclusive
                </span>
              ) : null}
            </button>
          ) : null}
          <div role="listitem" className="lt-setlist-song-item">
            <SetlistSongTile
              region={region}
              index={index}
              bpm={bpmByRegion[region.id]}
              layout={layout}
              isSelected={region.id === selectedRegionId}
              isActive={region.id === activeRegionId}
              isPending={region.id === pendingRegionId}
              isDropTarget={
                !dragPreview?.isPackage && dragPreview?.targetRegionId === region.id
              }
              progressFillRef={region.id === activeRegionId ? progressFillRef : undefined}
              actions={actions}
            />
          </div>
        </Fragment>
        );
      })}
      {canUseFiles ? <div role="listitem" className="lt-setlist-song-item is-add">
        <div className={`lt-setlist-add-song is-${layout}`}>
          <button
            type="button"
            className="lt-setlist-add-song-button"
            aria-label={t("setlistView.songs.newSong")}
            title={t("setlistView.songs.newSong")}
            onClick={() => void handleAddSong()}
          >
            <span className="material-symbols-outlined" aria-hidden="true">add</span>
            {/* The phone keeps the icon: the label would push the songs off. */}
            {isVertical || layout === "short" ? null : <span>{t("setlistView.songs.newSong")}</span>}
          </button>
          {FEATURE_FLAGS.songTemplates ? (
            <NewSongTemplateMenu onCreate={(template) => void handleAddSong(template)} />
          ) : null}
          <button
            type="button"
            className="lt-setlist-add-song-button"
            aria-label={t("setlistView.songs.importPackage")}
            title={t("setlistView.songs.importPackage")}
            onClick={() => {
              void onImportSongPackageFromDialog();
            }}
          >
            <span className="material-symbols-outlined" aria-hidden="true">folder_open</span>
          </button>
          {editing ? (
            <button
              type="button"
              className="lt-setlist-add-song-button"
              onClick={openLevelSongs}
            >
              <span className="material-symbols-outlined" aria-hidden="true">equalizer</span>
              {isVertical || layout === "short" ? null : <span>{t("setlistView.songs.levelSongs")}</span>}
            </button>
          ) : null}
        </div>
      </div> : null}
      {junctionIncomingId && canControl ? (
        <SetlistJunctionMenu
          regions={regions}
          incomingId={junctionIncomingId}
          anchorRef={junctionAnchorRef}
          defaultSeconds={defaultCrossfadeSeconds}
          onSnapshotApplied={onSnapshotApplied}
          onClose={closeJunctionMenu}
          stopOptions={
            <>
              {(["instant", "fade_out"] as const).map((mode) => (
                <button
                  key={mode}
                  type="button"
                  role="menuitemradio"
                  aria-checked={transitionMode === mode}
                  className={transitionMode === mode ? "is-active" : ""}
                  onClick={() => onTransitionModeChange(mode)}
                >
                  {mode === "fade_out" ? t("liveView.fadeOut") : t("liveView.cleanCut")}
                </button>
              ))}
              {onVampBetweenSongsChange ? (
                <SongGapVampToggle
                  enabled={vampBetweenSongs ?? false}
                  onChange={onVampBetweenSongsChange}
                />
              ) : null}
            </>
          }
        />
      ) : null}
    </div>
    <ScrollHint />
    </>
  );
}

export const SetlistSongRow = memo(SetlistSongRowComponent);
