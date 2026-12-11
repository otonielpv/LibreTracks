import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import { useCueLibraryStore } from "../cueLibraryStore";
import { createCommunityHandlers } from "./communityHandlers";
import { useCommunityStore } from "./communityStore";

/** Las acciones de la comunidad, instanciadas una vez por el panel de Cues. */
export function useCommunity() {
  const { t } = useTranslation();
  return useMemo(
    () =>
      createCommunityHandlers({
        reloadLibrary: () => useCueLibraryStore.getState().handlers?.load(),
        setStatus: (message) => useCommunityStore.getState().set({ message }),
        translate: (key, options) => t(key, options),
      }),
    [t],
  );
}
