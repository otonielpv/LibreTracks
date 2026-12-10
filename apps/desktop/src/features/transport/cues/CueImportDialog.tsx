import { useEffect, useState } from "react";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useTranslation } from "react-i18next";

import { destinationNames, openApplyCues } from "./applyCuesStore";
import { useCueImportStore } from "./cueImportStore";
import { useCueLibraryStore } from "./cueLibraryStore";
import type { TrackSummary } from "../desktopApi";

/** Lo leído de los ficheros: qué trae, qué se omitió, y dónde guardarlo. */
export function CueImportDialog({ tracks = [] }: { tracks?: TrackSummary[] }) {
  const { t } = useTranslation();
  const request = useCueImportStore((state) => state.request);
  const close = useCueImportStore((state) => state.close);
  const handlers = useCueLibraryStore((state) => state.handlers);
  const [name, setName] = useState("");
  const [targetTrack, setTargetTrack] = useState("");
  useEffect(() => {
    setName(request?.defaultName ?? "");
    setTargetTrack("");
  }, [request]);
  useDismissOnBack(close, Boolean(request));
  if (!request) return null;
  const { preview, regionId, dropSeconds } = request;
  const hasRules = preview.rules.length > 0;
  // «Colocar aquí» pone TODO en un instante: solo vale para clips sueltos. Un pack
  // con reglas se aplica a la canción, que sí respeta la posición de cada cue.
  const canPlaceHere = dropSeconds != null && !hasRules;
  const canChooseTrack = canPlaceHere || Boolean(regionId && hasRules);

  const save = async () => {
    const pack = await handlers?.saveImported(preview, name.trim() || request.defaultName);
    close();
    return pack;
  };

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={t("cues.import.title")}>
        <h2>{t("cues.import.title")}</h2>
        <p>
          {t("cues.import.summary", { items: preview.items.length, rules: preview.rules.length })}
        </p>
        {hasRules ? (
          <label className="lt-cue-field">
            <span>{t("cues.editor.name")}</span>
            <input value={name} onChange={(event) => setName(event.target.value)} />
          </label>
        ) : null}
        {canChooseTrack ? (
          <label className="lt-cue-field">
            <span>{t("cues.apply.targetTrack")}</span>
            <select value={targetTrack} onChange={(event) => setTargetTrack(event.target.value)}>
              <option value="">
                {t("cues.import.targetNew", { names: destinationNames(preview.items).join(", ") || "MIDI" })}
              </option>
              {tracks
                .filter((track) => track.kind === "midi")
                .map((track) => (
                  <option key={track.id} value={track.id}>
                    {track.name}
                  </option>
                ))}
            </select>
          </label>
        ) : null}
        {preview.warnings.length > 0 ? (
          <ul className="lt-cue-import-warnings">
            {preview.warnings.map((warning, index) => (
              <li key={`${warning.code}-${index}`} role="note">
                {t(`cues.import.warn.${warning.code}`, {
                  file: warning.file,
                  count: warning.count,
                  detail: warning.detail,
                })}
              </li>
            ))}
          </ul>
        ) : null}
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={close}>{t("cues.assign.cancel")}</button>
          <button type="button" disabled={preview.items.length === 0} onClick={() => void save()}>
            {t("cues.import.addToLibrary")}
          </button>
          {canPlaceHere ? (
            <button
              type="button"
              onClick={() => {
                const at = Math.max(0, dropSeconds ?? 0);
                void handlers?.place(
                  preview.items.map((item) => ({ item, atSeconds: at })),
                  targetTrack || null,
                );
                close();
              }}
            >
              {t("cues.import.placeHere")}
            </button>
          ) : null}
          {regionId && hasRules ? (
            <button
              type="button"
              className="is-primary"
              onClick={async () => {
                const pack = await save();
                if (pack) openApplyCues({ regionIds: [regionId], packId: pack.id, targetTrackId: targetTrack || null });
              }}
            >
              {t("cues.import.applyHere")}
            </button>
          ) : null}
        </div>
      </div>
    </div>
  );
}
