import { useEffect } from "react";
import { isTauriApp, listenToAudioMeters } from "../desktopApi";
import { meterDictionaryFromLevels, useMeterStore } from "../meterStore";
import { countUiActivity } from "../perf/uiActivity";
import { cancelSharedFrame, requestSharedFrame } from "../frameGate";

export function useAudioMeters() {
  useEffect(() => {
    if (!isTauriApp) {
      return () => {};
    }

    let active = true;
    let unlisten: (() => void) | undefined;
    let frameId: number | null = null;
    let pendingMeters: ReturnType<typeof meterDictionaryFromLevels> | null =
      null;

    const flushMeters = () => {
      frameId = null;
      if (!active || pendingMeters === null) {
        return;
      }

      useMeterStore.getState().setMeters(pendingMeters);
      pendingMeters = null;
    };

    void listenToAudioMeters((levels) => {
      if (!active) {
        return;
      }
      countUiActivity("meterEvents");

      pendingMeters = meterDictionaryFromLevels(levels);
      if (frameId === null) {
        frameId = requestSharedFrame(flushMeters);
      }
    }).then((nextUnlisten) => {
      if (!active) {
        nextUnlisten();
        return;
      }

      unlisten = nextUnlisten;
    });

    return () => {
      active = false;
      if (frameId !== null) {
        cancelSharedFrame(frameId);
      }
      pendingMeters = null;
      unlisten?.();
    };
  }, []);
}
