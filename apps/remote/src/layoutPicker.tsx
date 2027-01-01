import { BUILT_IN_LAYOUT_IDS, isBuiltInLayoutId } from "@libretracks/shared/remoteLayouts";
import { useEffect, useState, type FormEvent } from "react";

import { getRemoteStrings } from "./i18n";
import { DEVICE_LAYOUT, type LayoutSource } from "./layoutLibrary";
import { BUILT_IN_OPTIONS, RememberLayout } from "./layoutOptions";
import { Sheet } from "./sheet";
import type { RemoteLayoutControl } from "./useRemoteLayout";

const STRINGS = getRemoteStrings();

/** Which layout this device shows, and saving the one on screen to
 * LibreTracks for the others. */
export function LayoutPicker({ control, onClose }: { control: RemoteLayoutControl; onClose: () => void }) {
  const { source, library, edited, removed, name, saveState } = control;
  const [newName, setNewName] = useState("");
  const isLibraryLayout = source !== DEVICE_LAYOUT && !isBuiltInLayoutId(source);
  const { clearSaveState } = control;

  useEffect(() => clearSaveState(), [clearSaveState]);

  useEffect(() => {
    if (saveState === "saved") setNewName("");
  }, [saveState]);

  const option = (id: LayoutSource, title: string, hint: string | null) => {
    const active = id === source;
    return (
      <button
        key={id}
        type="button"
        role="radio"
        aria-checked={active}
        className={`layout-picker-option ${active ? "is-active" : ""}`}
        onClick={() => {
          // The one on screen again: just close, its edits stay.
          if (!active) control.pick(id);
          onClose();
        }}
      >
        <strong>{title}</strong>
        {active && edited ? <em>{STRINGS.layoutEditedHere}</em> : null}
        {hint ? <span>{hint}</span> : null}
      </button>
    );
  };

  const submitNew = (event: FormEvent) => {
    event.preventDefault();
    if (newName.trim()) control.saveAsNew(newName.trim());
  };

  return (
    <Sheet title={STRINGS.layouts} onClose={onClose}>
        <div className="layout-picker-list" role="radiogroup" aria-label={STRINGS.layouts}>
          {option(DEVICE_LAYOUT, STRINGS.layoutDevice, STRINGS.layoutDeviceHint)}

          {library && (library.length > 0 || removed) ? <h2>{STRINGS.layoutsSaved}</h2> : null}
          {library?.map((entry) => option(entry.id, entry.name, null))}
          {removed ? option(source, name || STRINGS.untitledTab, STRINGS.layoutRemovedHint) : null}

          <h2>{STRINGS.layoutsBuiltIn}</h2>
          {BUILT_IN_LAYOUT_IDS.map((id) => option(id, BUILT_IN_OPTIONS[id].name, BUILT_IN_OPTIONS[id].hint))}
        </div>

        <RememberLayout control={control} />

        {/* An app from before the library has nowhere to save. */}
        {library ? (
          <footer>
            {edited ? (
              <div className="layout-picker-row">
                {isLibraryLayout ? (
                  <button
                    type="button"
                    className="layout-picker-primary"
                    disabled={saveState === "saving"}
                    onClick={control.saveChanges}
                  >
                    {STRINGS.layoutSaveChanges}
                  </button>
                ) : null}
                {control.canReset ? (
                  <button type="button" onClick={control.reset}>
                    {STRINGS.layoutDiscardChanges}
                  </button>
                ) : null}
              </div>
            ) : null}
            <form className="layout-picker-row" onSubmit={submitNew}>
              <input
                type="text"
                value={newName}
                maxLength={60}
                placeholder={STRINGS.layoutNewName}
                aria-label={STRINGS.layoutNewName}
                onChange={(event) => setNewName(event.currentTarget.value)}
              />
              <button type="submit" disabled={!newName.trim() || saveState === "saving"}>
                {STRINGS.layoutSaveAsNew}
              </button>
            </form>
            <p role="status" className={saveState === "failed" ? "is-error" : ""}>
              {saveState === "saving"
                ? STRINGS.layoutSaving
                : saveState === "saved"
                  ? STRINGS.layoutSaved
                  : saveState === "failed"
                    ? STRINGS.layoutSaveFailed
                    : STRINGS.layoutSaveHint}
            </p>
          </footer>
        ) : null}
    </Sheet>
  );
}
