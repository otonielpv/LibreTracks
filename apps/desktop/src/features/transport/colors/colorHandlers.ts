import type {
  ClipSummary,
  SongView,
  TrackSummary,
  TransportSnapshot,
} from "@libretracks/shared/models";

/**
 * Dependencies for the track/clip colour handlers extracted from
 * TransportPanelContent. Each handler follows the same optimistic pattern:
 * call the engine, record the returned revision as optimistically applied,
 * patch the local `song` immediately, then publish the playback snapshot.
 *
 * The optimistic `setSong` patch is what keeps the colour change visible the
 * instant the user picks it, before the next snapshot round-trips — preserving
 * it is important, so it is mirrored exactly from the monolith.
 */
export type ColorHandlerDeps = {
  runAction: (action: () => Promise<void>) => Promise<void>;
  setSong: (update: (previous: SongView | null) => SongView | null) => void;
  applyPlaybackSnapshot: (snapshot: TransportSnapshot | null) => void;
  setStatus: (message: string) => void;
  /** i18n `t` for the status messages. */
  t: (key: string, options?: Record<string, unknown>) => string;
  optimisticallyAppliedRevisionsRef: { current: Set<number> };
  clipDisplayName: (clip: ClipSummary) => string;
  updateTrackColor: (input: {
    trackId: string;
    color: string | null;
  }) => Promise<TransportSnapshot>;
  updateClipColor: (
    clipId: string,
    color: string | null,
  ) => Promise<TransportSnapshot>;
  colorTracksByGroup: (trackIds: string[]) => Promise<TransportSnapshot>;
  sortTracksByGroup: () => Promise<TransportSnapshot>;
  /** Revisión de la canción cargada ahora mismo (por ref, no por estado). */
  getProjectRevision: () => number | null;
};

export function createColorHandlers(deps: ColorHandlerDeps) {
  const {
    runAction,
    setSong,
    applyPlaybackSnapshot,
    setStatus,
    t,
    optimisticallyAppliedRevisionsRef,
    clipDisplayName,
    updateTrackColor,
    updateClipColor,
    colorTracksByGroup,
    sortTracksByGroup,
    getProjectRevision,
  } = deps;

  /** Apply a finished snapshot: mark its revision optimistic + publish it. */
  const commitSnapshot = (snapshot: TransportSnapshot) => {
    optimisticallyAppliedRevisionsRef.current.add(snapshot.projectRevision);
  };

  const handleSetTrackColor = async (
    track: TrackSummary,
    color: string | null,
  ) => {
    await runAction(async () => {
      const nextSnapshot = await updateTrackColor({ trackId: track.id, color });
      commitSnapshot(nextSnapshot);
      setSong((previous) =>
        previous
          ? {
              ...previous,
              projectRevision: nextSnapshot.projectRevision,
              tracks: previous.tracks.map((candidate) =>
                candidate.id === track.id ? { ...candidate, color } : candidate,
              ),
            }
          : previous,
      );
      applyPlaybackSnapshot(nextSnapshot);
      setStatus(t("transport.status.trackColorUpdated", { name: track.name }));
    });
  };

  const handleSetTrackColors = async (
    tracks: TrackSummary[],
    color: string | null,
  ) => {
    if (tracks.length === 0) {
      return;
    }
    if (tracks.length === 1) {
      await handleSetTrackColor(tracks[0], color);
      return;
    }

    await runAction(async () => {
      let nextSnapshot: TransportSnapshot | null = null;
      const trackIds = new Set(tracks.map((track) => track.id));

      for (const track of tracks) {
        nextSnapshot = await updateTrackColor({ trackId: track.id, color });
      }
      if (!nextSnapshot) {
        return;
      }

      commitSnapshot(nextSnapshot);
      const snapshot = nextSnapshot;
      setSong((previous) =>
        previous
          ? {
              ...previous,
              projectRevision: snapshot.projectRevision,
              tracks: previous.tracks.map((candidate) =>
                trackIds.has(candidate.id)
                  ? { ...candidate, color }
                  : candidate,
              ),
            }
          : previous,
      );
      applyPlaybackSnapshot(nextSnapshot);
      setStatus(t("transport.status.trackColorsUpdated", { count: tracks.length }));
    });
  };

  const handleSetClipColor = async (
    clip: ClipSummary,
    color: string | null,
  ) => {
    await runAction(async () => {
      const nextSnapshot = await updateClipColor(clip.id, color);
      commitSnapshot(nextSnapshot);
      setSong((previous) =>
        previous
          ? {
              ...previous,
              projectRevision: nextSnapshot.projectRevision,
              clips: previous.clips.map((candidate) =>
                candidate.id === clip.id ? { ...candidate, color } : candidate,
              ),
            }
          : previous,
      );
      applyPlaybackSnapshot(nextSnapshot);
      setStatus(t("transport.status.clipColorUpdated", { name: clipDisplayName(clip) }));
    });
  };

  /**
   * El color de una seleccion de clips.
   *
   * Igual que `handleSetTrackColors`: uno solo va por el camino de siempre —con
   * su mensaje de estado— y varios se aplican en una sola accion, para que el
   * historial guarde UNA entrada y no una por clip.
   */
  const handleSetClipColors = async (
    clips: ClipSummary[],
    color: string | null,
  ) => {
    if (clips.length === 0) {
      return;
    }
    if (clips.length === 1) {
      await handleSetClipColor(clips[0], color);
      return;
    }

    await runAction(async () => {
      let nextSnapshot: TransportSnapshot | null = null;
      const clipIds = new Set(clips.map((clip) => clip.id));

      for (const clip of clips) {
        nextSnapshot = await updateClipColor(clip.id, color);
      }
      if (!nextSnapshot) {
        return;
      }

      commitSnapshot(nextSnapshot);
      const snapshot = nextSnapshot;
      setSong((previous) =>
        previous
          ? {
              ...previous,
              projectRevision: snapshot.projectRevision,
              clips: previous.clips.map((candidate) =>
                clipIds.has(candidate.id)
                  ? { ...candidate, color }
                  : candidate,
              ),
            }
          : previous,
      );
      applyPlaybackSnapshot(nextSnapshot);
      setStatus(t("transport.status.clipColorsUpdated", { count: clips.length }));
    });
  };

  /**
   * Colorea por grupo (guía, batería, guitarras…) las pistas dadas, o todas si
   * la lista va vacía. El backend decide el color de cada una por su nombre,
   * así que no hay parche optimista: la revisión nueva recarga la canción.
   * Devuelve si cambió algo (la revisión solo avanza si alguna se reconoció).
   */
  const handleColorTracksByGroup = async (trackIds: string[]) => {
    let changed = false;
    await runAction(async () => {
      const previousRevision = getProjectRevision();
      const nextSnapshot = await colorTracksByGroup(trackIds);
      changed = previousRevision !== nextSnapshot.projectRevision;
      applyPlaybackSnapshot(nextSnapshot);
    });
    return changed;
  };

  /** Reordena las pistas por grupo. Igual que el color: sin parche optimista,
   * y devuelve si el orden cambió. */
  const handleSortTracksByGroup = async () => {
    let changed = false;
    await runAction(async () => {
      const previousRevision = getProjectRevision();
      const nextSnapshot = await sortTracksByGroup();
      changed = previousRevision !== nextSnapshot.projectRevision;
      applyPlaybackSnapshot(nextSnapshot);
    });
    return changed;
  };

  return {
    handleColorTracksByGroup,
    handleSortTracksByGroup,
    handleSetTrackColor,
    handleSetTrackColors,
    handleSetClipColor,
    handleSetClipColors,
  };
}

export type ColorHandlers = ReturnType<typeof createColorHandlers>;
