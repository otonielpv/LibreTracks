import { useNetworkPermissions } from "../../network/useNetworkPermissions";
import {
  memo,
  useCallback,
  useMemo,
  type MouseEvent as ReactMouseEvent,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";

import { formatBpm, regionEffectiveKey, type SongRegionSummary } from "../desktopApi";
import { KeySequenceLabel } from "../keyChanges/SoundingKeyLabel";
import { MidiMappable } from "../midi/MidiMappable";
import { formatLiveClock } from "../live/liveMarkerModel";
import { SongReorderHandle, type SongReorderHandleProps } from "../songs/SongReorderHandle";
import { SONG_REORDER_ID_ATTRIBUTE } from "../songs/useSongReorder";
import { ArrangementBadge } from "../structure/ArrangementBadge";
import { SongCover } from "../songs/SongCoverImage";
import { useTransportStore } from "../store";
import type { SongViewBindings } from "../songs/songViewBindings";
import { SONG_DROP_CLASS, songDropHandlers } from "./songDrop";
import type { SetlistLayoutClass } from "./useSetlistLayout";
import { ReferenceChip } from "../reference/ReferenceChip";

/** The stable callbacks every tile shares (created once by the row). */
export type SetlistSongTileActions = {
  /** Click / tap: select, and cue the song when the transport is stopped. */
  onActivate: (regionId: string) => void;
  onPlaySong: SongViewBindings["onPlaySong"];
  onSongContextMenu: SongViewBindings["onSongContextMenu"];
  onDropOsFilesIntoSong: SongViewBindings["onDropOsFilesIntoSong"];
  onDropLibraryAssetsIntoSong: SongViewBindings["onDropLibraryAssetsIntoSong"];
  reorderHandleProps?: (regionId: string) => SongReorderHandleProps;
  reorderSurfaceProps?: (regionId: string) => {
    onPointerDown: SongReorderHandleProps["onPointerDown"];
  };
};

type SetlistSongTileProps = {
  region: SongRegionSummary;
  index: number;
  bpm: number | undefined;
  layout: SetlistLayoutClass;
  isSelected: boolean;
  isActive: boolean;
  isPending: boolean;
  isDropTarget: boolean;
  /** Only the sounding tile gets it: the row's rAF loop writes its width. */
  progressFillRef?: RefObject<HTMLSpanElement | null>;
  actions: SetlistSongTileActions;
};

/**
 * One song card, Playback-style. It only SHOWS data (number, name, key, BPM,
 * duration, arrangement) and has two buttons, ▶ and «…». No faders, no inline
 * editors: the master lives in the console (step 06) and the settings in
 * Edit → Song (step 07).
 */
function SetlistSongTileComponent({
  region,
  index,
  bpm,
  layout,
  isSelected,
  isActive,
  isPending,
  isDropTarget,
  progressFillRef,
  actions,
}: SetlistSongTileProps) {
  const { t } = useTranslation();
  const regionId = region.id;
  const isSounding = useTransportStore((state) => isActive && state.playback?.playbackState === "playing");
  const { canControl, canEdit, canUseFiles } = useNetworkPermissions();
  const songKey = regionEffectiveKey(region);
  const duration = formatLiveClock(region.endSeconds - region.startSeconds);
  const bpmLabel = bpm !== undefined ? `${formatBpm(bpm)} BPM` : null;
  const handleProps = useMemo(
    () => actions.reorderHandleProps?.(regionId),
    [actions, regionId],
  );
  const surfaceProps = useMemo(
    () => actions.reorderSurfaceProps?.(regionId),
    [actions, regionId],
  );

  const openMenu = useCallback(
    (event: ReactMouseEvent<HTMLElement>) => {
      event.preventDefault();
      event.stopPropagation();
      actions.onSongContextMenu(event, regionId);
    },
    [actions, regionId],
  );

  const dropHandlers = useMemo(
    () =>
      songDropHandlers(regionId, {
        onDropOsFilesIntoSong: actions.onDropOsFilesIntoSong,
        onDropLibraryAssetsIntoSong: actions.onDropLibraryAssetsIntoSong,
      }),
    [actions, regionId],
  );

  const className = [
    "lt-setlist-song-tile",
    SONG_DROP_CLASS,
    `is-${layout}`,
    region.coverImage ? "has-cover" : "",
    isSelected ? "is-selected" : "",
    isSounding ? "is-playing" : "",
    isPending ? "is-queued" : "",
    isDropTarget ? "is-drop-target" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div
      className={className}
      data-region-id={regionId}
      {...{ [SONG_REORDER_ID_ATTRIBUTE]: regionId }}
      role="button"
      tabIndex={0}
      aria-pressed={isSelected}
      aria-current={isSounding ? "true" : undefined}
      aria-label={t("setlistView.songs.tileLabel", { index: index + 1, name: region.name })}
      title={t("setlistView.songs.tileLabel", { index: index + 1, name: region.name })}
      onClick={() => actions.onActivate(regionId)}
      onDoubleClick={() => canControl && actions.onPlaySong(regionId, region.name)}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return;
        if (event.key === "Enter" && canControl) actions.onPlaySong(regionId, region.name);
        else if (event.key === " ") {
          event.preventDefault();
          actions.onActivate(regionId);
        }
      }}
      onContextMenu={canEdit ? openMenu : undefined}
      onDragOver={canUseFiles ? dropHandlers.onDragOver : undefined}
      onDrop={canUseFiles ? dropHandlers.onDrop : undefined}
      onPointerDown={surfaceProps?.onPointerDown}
    >
      {handleProps ? (
        <SongReorderHandle
          name={region.name}
          handleProps={handleProps}
          className="lt-setlist-song-grip"
        />
      ) : null}
      <span className="lt-setlist-song-artwork">
        <SongCover region={region} />
        <ReferenceChip regionId={region.id} className="is-on-cover" />
        {!region.coverImage ? <span className="material-symbols-outlined lt-setlist-cover-placeholder" aria-hidden="true">music_note</span> : null}
        <span className="lt-setlist-cover-index">
          {index + 1}
          {isSounding ? (
            <span className="lt-setlist-playing-indicator" role="status"
              aria-label={t("transport.status.songStarted", { name: region.name })}
              title={t("transport.status.songStarted", { name: region.name })}>
              <span aria-hidden="true" /><span aria-hidden="true" /><span aria-hidden="true" />
            </span>
          ) : null}
        </span>
        {/* En la carátula y no en la fila de datos: ahí competía con nota,
            BPM y duración y se cortaba en «Medley: Med…». El enlace entre
            tarjetas (SetlistSongRow) dice además qué canciones van seguidas. */}
        {region.medley ? (
          <span
            className="lt-setlist-medley-chip"
            title={t("transport.medley.badge", { name: region.medley })}
          >
            <span className="material-symbols-outlined" aria-hidden="true">link</span>
            <span className="lt-setlist-medley-chip-name">{region.medley}</span>
          </span>
        ) : null}
      </span>
      <span className="lt-setlist-song-main">
        <span className="lt-setlist-song-name" title={region.name}>
          {region.name}
        </span>
        <span className="lt-setlist-song-meta">
          {/* Every key of the song, the one sounding lit: a modulation shows
              here as «D → E» (it used to show only the first key). */}
          {songKey ? (
            <span className="lt-setlist-song-key">
              <KeySequenceLabel region={region} />
            </span>
          ) : null}
          {layout !== "short" && bpmLabel ? (
            <span className="lt-setlist-song-bpm">{bpmLabel}</span>
          ) : null}
          {layout !== "short" ? (
            <span className="lt-setlist-song-duration">{duration}</span>
          ) : null}
        </span>
      </span>
      {layout !== "short" ? <ArrangementBadge region={region} /> : null}
      <span className="lt-setlist-song-actions" data-no-song-reorder="">
        {/* The same MIDI learn target as Live's play button. */}
        <MidiMappable target={canControl ? `action:jump_song_${index + 1}` : ""} label={region.name}>
        <button
          type="button"
          className="lt-setlist-song-button lt-setlist-song-play"
          disabled={!canControl}
          aria-label={t("setlistView.songs.play", { name: region.name })}
          title={t("setlistView.songs.play", { name: region.name })}
          onClick={(event) => {
            event.stopPropagation();
            actions.onPlaySong(regionId, region.name);
          }}
          onDoubleClick={(event) => event.stopPropagation()}
        >
          <span className="material-symbols-outlined" aria-hidden="true">
            play_arrow
          </span>
        </button>
        </MidiMappable>
        <button
          type="button"
          className="lt-setlist-song-button"
          disabled={!canEdit}
          aria-label={t("setlistView.songs.menu", { name: region.name })}
          title={t("setlistView.songs.menu", { name: region.name })}
          onClick={openMenu}
          onDoubleClick={(event) => event.stopPropagation()}
        >
          <span className="material-symbols-outlined" aria-hidden="true">
            more_horiz
          </span>
        </button>
      </span>
      {isActive ? (
        <span className="lt-setlist-song-progress" aria-hidden="true">
          <span ref={progressFillRef} className="lt-setlist-song-progress-fill" />
        </span>
      ) : null}
    </div>
  );
}

export const SetlistSongTile = memo(SetlistSongTileComponent);
