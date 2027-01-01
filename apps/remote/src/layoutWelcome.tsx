import { BUILT_IN_LAYOUT_IDS } from "@libretracks/shared/remoteLayouts";
import { useEffect, useRef, useState } from "react";

import { getRemoteStrings } from "./i18n";
import { DEVICE_LAYOUT, type LayoutSource } from "./layoutLibrary";
import { BUILT_IN_OPTIONS, LayoutIcon, RememberLayout, SAVED_LAYOUT_ICON } from "./layoutOptions";
import { hasOwnLayout } from "./remoteLayout";
import type { RemoteLayoutControl } from "./useRemoteLayout";

const STRINGS = getRemoteStrings();

/** The first thing a new device shows: what it is for. One tap and it is set
 * up; from then on it opens straight on that, unless told to ask every time. */
export function LayoutWelcome({ control }: { control: RemoteLayoutControl }) {
  const ref = useRef<HTMLElement | null>(null);
  const saved = control.library ?? [];
  // Arranged here before there was anything to pick: it has to be on offer.
  const [own] = useState(hasOwnLayout);

  useEffect(() => ref.current?.focus(), []);

  const option = (id: LayoutSource, name: string, hint: string | null, icon: string) => (
    <button key={id} type="button" className="layout-welcome-option" onClick={() => control.pick(id)}>
      <LayoutIcon path={icon} />
      <span>
        <strong>{name}</strong>
        {hint ? <small>{hint}</small> : null}
      </span>
    </button>
  );

  return (
    <section
      ref={ref}
      className="layout-welcome"
      role="dialog"
      aria-modal="true"
      aria-labelledby="layout-welcome-title"
      tabIndex={-1}
    >
      <div className="layout-welcome-content">
        <header>
          <h1 id="layout-welcome-title">{STRINGS.welcomeTitle}</h1>
          <p>{STRINGS.welcomeHint}</p>
        </header>
        <RememberLayout control={control} />
        {own ? (
          <div className="layout-welcome-list">
            {option(DEVICE_LAYOUT, STRINGS.layoutDevice, STRINGS.layoutDeviceHint, SAVED_LAYOUT_ICON)}
          </div>
        ) : null}
        {saved.length > 0 ? (
          <>
            <h2>{STRINGS.layoutsSaved}</h2>
            <div className="layout-welcome-list">
              {saved.map((entry) => option(entry.id, entry.name, null, SAVED_LAYOUT_ICON))}
            </div>
            <h2>{STRINGS.layoutsBuiltIn}</h2>
          </>
        ) : null}
        <div className="layout-welcome-list">
          {BUILT_IN_LAYOUT_IDS.map((id) => {
            const { name, hint, icon } = BUILT_IN_OPTIONS[id];
            return option(id, name, hint, icon);
          })}
        </div>
      </div>
    </section>
  );
}
