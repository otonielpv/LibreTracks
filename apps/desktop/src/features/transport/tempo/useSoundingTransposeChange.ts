import { useCallback } from "react";

import { soundingPitchChangeIn, useSoundingKeyStore } from "../keyChanges/soundingKeyStore";

/**
 * El control de transposición de la canción (barra de la DAW) edita lo que
 * SUENA bajo el cabezal: pasado un cambio de tono, ese cambio; antes, la
 * transposición de la canción. Así el +3 de la pista de tono se ve y se cambia
 * desde el mismo sitio que la transposición de siempre.
 */
export function useSoundingTransposeChange(
  regionId: string | null | undefined,
  onSongTransposeChange: (semitones: number) => void,
  setPitchChangeSemitones: (changeId: string, semitones: number) => unknown,
): (semitones: number) => void {
  const changeId = useSoundingKeyStore((state) => soundingPitchChangeIn(state, regionId)?.id ?? null);
  return useCallback(
    (semitones: number) => {
      if (changeId) void setPitchChangeSemitones(changeId, semitones);
      else onSongTransposeChange(semitones);
    },
    [changeId, onSongTransposeChange, setPitchChangeSemitones],
  );
}
