import { useEffect, useMemo } from "react";

import { createCueLibraryHandlers, type CueLibraryHandlerDeps } from "./cueLibraryHandlers";
import { useCueLibraryStore } from "./cueLibraryStore";

/**
 * Instancia las acciones de la biblioteca una vez y las deja en el store para
 * que los menús del timeline las usen sin pasar por React. El monolito solo
 * llama a este hook.
 */
export function useCueLibraryHandlers(deps: CueLibraryHandlerDeps) {
  const handlers = useMemo(
    () => createCueLibraryHandlers(deps),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [deps.runAction, deps.applyPlaybackSnapshot, deps.setStatus, deps.translate, deps.refreshSongView],
  );
  useEffect(() => {
    useCueLibraryStore.getState().setHandlers(handlers);
    return () => useCueLibraryStore.getState().setHandlers(null);
  }, [handlers]);
  return handlers;
}
