import { useEffect, useState } from "react";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useTranslation } from "react-i18next";

import type { CueAssignment, CuePackPreview, TrackSummary } from "../desktopApi";
import { destinationNames, useApplyCuesStore } from "./applyCuesStore";
import { CueAssignDialog } from "./CueAssignDialog";
import { useCueLibraryStore } from "./cueLibraryStore";

const sameTitle = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();

/**
 * «Aplicar cues…»: pack → vista previa por canción → «Asignar» si hace falta →
 * aplicar. Las cuatro vistas llegan aquí por `openApplyCues`.
 */
export function ApplyCuesDialog({ tracks, scenes }: { tracks: TrackSummary[]; scenes?: { id: string; name: string }[] }) {
  const { t } = useTranslation();
  const target = useApplyCuesStore((state) => state.target);
  const close = useApplyCuesStore((state) => state.close);
  const packs = useCueLibraryStore((state) => state.data.packs);
  const handlers = useCueLibraryStore((state) => state.handlers);
  const [packId, setPackId] = useState<string>("");
  const [preview, setPreview] = useState<CuePackPreview | null>(null);
  const [assigning, setAssigning] = useState(false);
  const [targetTrack, setTargetTrack] = useState("");

  useEffect(() => {
    if (!target) return;
    void handlers?.load();
    setPackId(target.packId ?? "");
    setPreview(null);
    setAssigning(false);
    setTargetTrack(target.targetTrackId ?? "");
  }, [target, handlers]);

  useEffect(() => {
    if (!target || !packId) return;
    let live = true;
    void handlers?.previewPack(packId, target.regionIds).then((next) => live && setPreview(next ?? null));
    return () => {
      live = false;
    };
  }, [target, packId, handlers]);

  useDismissOnBack(close, Boolean(target));
  if (!target) return null;
  const fromReference = packs.find((pack) => pack.id === packId)?.fromReference ?? null;

  const apply = async (assignments?: CueAssignment[]) => {
    await handlers?.applyPack(packId, target.regionIds, assignments, targetTrack || null);
    close();
  };

  if (assigning && preview) {
    return (
      <CueAssignDialog
        tracks={tracks}
        scenes={scenes}
        unresolved={preview.unresolved.map((group) => ({
          itemId: "",
          itemName: group.itemNames.join(", "),
          kind: group.kind,
          name: group.name,
        }))}
        onConfirm={(assignments) => void apply(assignments)}
        onCancel={() => setAssigning(false)}
      />
    );
  }

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={t("cues.apply.title")}>
        <h2>{t("cues.apply.title")}</h2>
        <label className="lt-cue-field">
          <span>{t("cues.apply.pack")}</span>
          <select value={packId} onChange={(event) => setPackId(event.target.value)}>
            <option value="">{t("cues.apply.choosePack")}</option>
            {packs.map((pack) => (
              <option key={pack.id} value={pack.id}>
                {pack.name}
              </option>
            ))}
          </select>
        </label>
        <label className="lt-cue-field">
          <span>{t("cues.apply.targetTrack")}</span>
          <select value={targetTrack} onChange={(event) => setTargetTrack(event.target.value)}>
            <option value="">
              {t("cues.apply.targetAuto", {
                names: destinationNames(packs.find((pack) => pack.id === packId)?.items ?? []).join(", ") || "MIDI",
              })}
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
        {preview && fromReference && preview.songs.some((song) => !sameTitle(song.regionName, fromReference)) ? (
          <p role="alert">{t("reference.mismatchWarning", { source: fromReference })}</p>
        ) : null}
        {preview ? (
          <ul className="lt-cue-apply-songs">
            {preview.songs.map((song) => (
              <li key={song.regionId}>
                <strong>{song.regionName}</strong>
                {song.noMatch ? (
                  <p role="alert">{t("cues.apply.noMarkers")}</p>
                ) : (
                  <p>
                    {t("cues.apply.counts", {
                      toPlace: song.toPlace.length,
                      toReplace: song.toReplace.length,
                      keptCount: song.kept.length,
                    })}
                  </p>
                )}
              </li>
            ))}
          </ul>
        ) : null}
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={close}>{t("cues.assign.cancel")}</button>
          <button
            type="button"
            className="is-primary"
            disabled={!preview}
            onClick={() => (preview && preview.unresolved.length > 0 ? setAssigning(true) : void apply())}
          >
            {t("cues.apply.confirm")}
          </button>
        </div>
      </div>
    </div>
  );
}
