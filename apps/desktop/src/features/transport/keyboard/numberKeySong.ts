import { useEffect } from "react";

/**
 * The song the number keys jump within, when a view shows one of its own.
 * Setlist and Live can show a song that is not the one under the playhead,
 * and there the keys must follow what is on screen. `null`: no such view is
 * mounted, so the song under the playhead is used.
 */
let shownRegionId: string | null = null;

/** Mounted by the views that show a single song's sections. */
export function useNumberKeySong(regionId: string | null): void {
  useEffect(() => {
    shownRegionId = regionId;
    return () => {
      shownRegionId = null;
    };
  }, [regionId]);
}

export function numberKeySongId(): string | null {
  return shownRegionId;
}
