import { useEffect, useMemo, useRef } from "react";

import { createClipTrimDrag, type ClipTrimDragDeps } from "./clipTrimDrag";

type LiveDeps = Omit<ClipTrimDragDeps, "updateWindow" | "target">;

/**
 * El recorte por bordes, creado una vez. Las funciones del panel cambian de
 * identidad en cada render: se leen de una ref en vez de rehacer el gesto (y
 * perder uno en curso). Como `useClipFadeDrag`.
 */
export function useClipTrimDrag(deps: LiveDeps) {
  const depsRef = useRef(deps);
  depsRef.current = deps;
  const drag = useMemo(
    () =>
      createClipTrimDrag({
        getCameraX: () => depsRef.current.getCameraX(),
        getPixelsPerSecond: () => depsRef.current.getPixelsPerSecond(),
        getRegions: () => depsRef.current.getRegions(),
        snapSeconds: (seconds, allowSnap) => depsRef.current.snapSeconds(seconds, allowSnap),
        runAction: (action) => depsRef.current.runAction(action),
        applyPlaybackSnapshot: (snapshot) => depsRef.current.applyPlaybackSnapshot(snapshot),
      }),
    [],
  );
  useEffect(() => () => drag.cancel(), [drag]);
  return drag;
}
