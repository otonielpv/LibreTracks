import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  getEffectiveBpmAt,
  transposeKey,
  type SongRegionSummary,
  type SongView,
  type StructureSectionSummary,
} from "@libretracks/shared/models";

import { createMedley, getSettings, getSongSectionsPreview, getSongView } from "../desktopApi";
import { parseFadeSeconds } from "../songs/songFades";
import { MAX_TRANSITION_FADE_SECONDS } from "../crossfade/crossfadeHandlers";
import { usePortraitWhileOpen } from "../mobile/usePortraitWhileOpen";
import { useSongStore } from "../songStore";
import { formatTempoBpm } from "../tempo/tempoEnvelope";
import { medleyErrorMessage, type MedleyErrorMessage } from "./medleyError";
import { planMedleyTransposes, type MedleyKeyStrategy } from "./medleyKeys";
import { songsInOrder, useMedleyStore } from "./medleyStore";
import { recordFlowFailure } from "../../telemetry/operationTelemetry";

type KeyChoice = "keep" | "first" | "smooth" | "lift1" | "lift2";
type TempoChoice = "keep" | "first" | "custom";

type Entry = {
  regionId: string;
  /** Secciones que suenan (ids de marca); `null` = la canción como está. */
  sections: string[] | null;
};

const KEY_CHOICES: KeyChoice[] = ["keep", "first", "smooth", "lift1", "lift2"];

function keyStrategy(choice: KeyChoice): { strategy: MedleyKeyStrategy; step: number } {
  if (choice === "lift1") return { strategy: "lift", step: 1 };
  if (choice === "lift2") return { strategy: "lift", step: 2 };
  return { strategy: choice, step: 1 };
}

/** Nota original con la que acaba la canción (la de su último cambio). */
function endKeyOf(region: SongRegionSummary): string | null {
  const changes = region.keyChanges ?? [];
  return changes.length > 0 ? changes[changes.length - 1].key : (region.key ?? null);
}

/** Lo que el último cambio de tono deja la canción por encima (o debajo) de
 * su transposición al acabar. */
function endPitchOffsetOf(region: SongRegionSummary): number {
  const changes = [...(region.pitchChanges ?? [])].sort((a, b) => a.startSeconds - b.startSeconds);
  const last = changes[changes.length - 1];
  return last ? last.semitones - region.transposeSemitones : 0;
}

function signed(value: number): string {
  return value > 0 ? `+${value}` : `${value}`;
}

/** Monta el asistente de medley cuando se abre desde un menú. */
export function MedleyDialogHost({ onStatus }: { onStatus?: (message: string) => void }) {
  const song = useSongStore((state) => state.song);
  const regionIds = useMedleyStore((state) => state.regionIds);
  const name = useMedleyStore((state) => state.name);
  if (!song || !regionIds) return null;
  return <MedleyDialog
      key={regionIds.join("|")}
      song={song}
      initialIds={regionIds}
      initialName={name}
      onStatus={onStatus}
    />;
}

/**
 * «Crear medley»: elegir canciones y su orden, qué secciones suenan de cada
 * una, cómo se enlazan los tonos y si comparten tempo. Las canciones del
 * medley suenan de corrido (sin la pausa ni el vamp entre canciones).
 */
function MedleyDialog({
  song,
  initialIds,
  initialName,
  onStatus,
}: {
  song: SongView;
  initialIds: string[];
  initialName: string | null;
  onStatus?: (message: string) => void;
}) {
  const { t } = useTranslation();
  // Teléfono: en vertical, como los menús de revisar (plan portrait-text-modals):
  // la lista de canciones y sus secciones no cabían tumbadas.
  const close = usePortraitWhileOpen(useMedleyStore((state) => state.close));
  const regions = useMemo(() => songsInOrder(song.regions), [song.regions]);
  const byId = useMemo(() => new Map(regions.map((region) => [region.id, region])), [regions]);

  const [name, setName] = useState(initialName ?? t("transport.medley.defaultName"));
  const [entries, setEntries] = useState<Entry[]>(() =>
    initialIds.filter((id) => byId.has(id)).map((regionId) => ({ regionId, sections: null })),
  );
  const [keyChoice, setKeyChoice] = useState<KeyChoice>("keep");
  const [tempoChoice, setTempoChoice] = useState<TempoChoice>("keep");
  const [customBpm, setCustomBpm] = useState("");
  const [closeGaps, setCloseGaps] = useState(true);
  // Fundido entre canciones: vacío = no tocar los de ahora; el ajuste global
  // es solo lo que se propone.
  const [crossfade, setCrossfade] = useState("");
  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((settings) => {
        const proposed = settings?.defaultCrossfadeSeconds ?? 0;
        if (!cancelled && proposed > 0) setCrossfade(String(proposed));
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);
  const crossfadeValue = crossfade.trim() === "" ? null : parseFadeSeconds(crossfade);
  const crossfadeInvalid = crossfade.trim() !== "" && crossfadeValue === null;
  // Crossfade con solape: vacío = no tocar los de ahora.
  const [overlap, setOverlap] = useState("");
  const overlapValue = overlap.trim() === "" ? null : parseFadeSeconds(overlap);
  const overlapInvalid = overlap.trim() !== "" && overlapValue === null;
  const [expanded, setExpanded] = useState<string | null>(null);
  const [sections, setSections] = useState<Record<string, StructureSectionSummary[]>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<MedleyErrorMessage | null>(null);

  // Las secciones de cada canción, al desplegarla.
  useEffect(() => {
    if (!expanded || sections[expanded]) return;
    let cancelled = false;
    getSongSectionsPreview(expanded)
      .then((list) => {
        if (!cancelled) setSections((current) => ({ ...current, [expanded]: list }));
      })
      .catch(() => {
        if (!cancelled) setSections((current) => ({ ...current, [expanded]: [] }));
      });
    return () => {
      cancelled = true;
    };
  }, [expanded, sections]);

  const songs = entries.map((entry) => byId.get(entry.regionId)).filter(Boolean) as SongRegionSummary[];
  const { strategy, step } = keyStrategy(keyChoice);
  const transposes = planMedleyTransposes(
    songs.map((region) => ({
      startKey: region.key ?? null,
      endKey: endKeyOf(region),
      transpose: region.transposeSemitones,
      endPitchOffset: endPitchOffsetOf(region),
    })),
    strategy,
    step,
  );
  const firstBpm = songs[0] ? getEffectiveBpmAt(song, songs[0].startSeconds + 0.001) : null;
  const customValue = Number(customBpm.replace(",", "."));
  const targetBpm =
    tempoChoice === "first"
      ? firstBpm
      : tempoChoice === "custom" && Number.isFinite(customValue) && customValue >= 20 && customValue <= 300
        ? customValue
        : null;
  const tempoInvalid = tempoChoice === "custom" && targetBpm === null;
  const canCreate =
    songs.length >= 2 && name.trim().length > 0 && !tempoInvalid && !crossfadeInvalid && !overlapInvalid && !busy;
  const available = regions.filter((region) => !entries.some((entry) => entry.regionId === region.id));

  const move = (index: number, delta: number) =>
    setEntries((current) => {
      const next = [...current];
      const target = index + delta;
      if (target < 0 || target >= next.length) return current;
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });

  const toggleSection = (regionId: string, markerId: string) =>
    setEntries((current) =>
      current.map((entry) => {
        if (entry.regionId !== regionId) return entry;
        const all = (sections[regionId] ?? []).map((section) => section.markerId);
        const chosen = entry.sections ?? all;
        const next = chosen.includes(markerId)
          ? chosen.filter((id) => id !== markerId)
          : all.filter((id) => id === markerId || chosen.includes(id));
        return { ...entry, sections: next.length === all.length ? null : next };
      }),
    );

  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      await createMedley({
        name: name.trim(),
        songs: entries.map((entry, index) => ({
          regionId: entry.regionId,
          sectionMarkerIds: entry.sections && entry.sections.length > 0 ? entry.sections : null,
          transposeSemitones: transposes[index] ?? null,
        })),
        targetBpm,
        closeGaps,
        crossfadeSeconds:
          crossfadeValue === null ? null : Math.min(crossfadeValue, MAX_TRANSITION_FADE_SECONDS),
        overlapSeconds: overlapValue === null ? null : Math.min(overlapValue, MAX_TRANSITION_FADE_SECONDS),
      });
      useSongStore.getState().setSong(await getSongView());
      // Sin esto, creado desde la DAW parecía que no había pasado nada.
      onStatus?.(t("transport.medley.created", { name: name.trim(), count: entries.length }));
      close();
    } catch (cause) {
      void recordFlowFailure("medley", cause);
      setError(medleyErrorMessage(cause, t, useSongStore.getState().song));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="lt-modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="lt-medley-title">
      <div className="lt-settings-modal lt-medley-modal">
        <header className="lt-settings-modal-header">
          <div>
            <h2 id="lt-medley-title">{t("transport.medley.title")}</h2>
            <p>{t("transport.medley.body")}</p>
          </div>
        </header>

        <label className="lt-song-info-field">
          <span>{t("transport.medley.name")}</span>
          <input
            className="lt-pads-select"
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </label>

        <ol className="lt-medley-songs" aria-label={t("transport.medley.songs")}>
          {songs.map((region, index) => {
            const entry = entries[index];
            const from = transposeKey(region.key, region.transposeSemitones);
            const to = transposeKey(region.key, transposes[index]);
            const delta = transposes[index] - region.transposeSemitones;
            const list = sections[region.id];
            const chosen = entry.sections;
            return (
              <li key={region.id} className="lt-medley-song">
                <div className="lt-medley-song-row">
                  <span className="lt-medley-song-index">{index + 1}</span>
                  <span className="lt-medley-song-name">{region.name}</span>
                  <span className="lt-medley-song-key">
                    {from ? (delta !== 0 && to ? `${from} → ${to} (${signed(delta)})` : from) : t("transport.medley.noKey")}
                  </span>
                  <button
                    type="button"
                    className="lt-medley-icon-button"
                    aria-label={t("transport.medley.sections")}
                    aria-expanded={expanded === region.id}
                    onClick={() => setExpanded((current) => (current === region.id ? null : region.id))}
                  >
                    {chosen ? t("transport.medley.someSections", { count: chosen.length }) : t("transport.medley.wholeSong")}
                  </button>
                  <button
                    type="button"
                    className="lt-medley-icon-button"
                    aria-label={t("transport.medley.moveUp")}
                    disabled={index === 0}
                    onClick={() => move(index, -1)}
                  >
                    ↑
                  </button>
                  <button
                    type="button"
                    className="lt-medley-icon-button"
                    aria-label={t("transport.medley.moveDown")}
                    disabled={index === songs.length - 1}
                    onClick={() => move(index, 1)}
                  >
                    ↓
                  </button>
                  <button
                    type="button"
                    className="lt-medley-icon-button"
                    aria-label={t("transport.medley.remove")}
                    onClick={() => setEntries((current) => current.filter((_, at) => at !== index))}
                  >
                    ✕
                  </button>
                </div>
                {expanded === region.id ? (
                  <div className="lt-medley-sections">
                    {!list ? (
                      <small>{t("transport.medley.loadingSections")}</small>
                    ) : list.length === 0 ? (
                      <small>{t("transport.medley.noSections")}</small>
                    ) : (
                      list.map((section) => {
                        const on = !chosen || chosen.includes(section.markerId);
                        return (
                          <button
                            key={section.markerId}
                            type="button"
                            className={`lt-medley-section-chip${on ? " is-on" : ""}`}
                            aria-pressed={on}
                            onClick={() => toggleSection(region.id, section.markerId)}
                          >
                            {section.implicit ? t("transport.medley.startSection") : section.name}
                            <small>{t("transport.medley.bars", { count: Math.round(section.bars) })}</small>
                          </button>
                        );
                      })
                    )}
                  </div>
                ) : null}
              </li>
            );
          })}
        </ol>

        {available.length > 0 ? (
          <label className="lt-song-info-field">
            <span>{t("transport.medley.addSong")}</span>
            <select
              className="lt-pads-select"
              value=""
              onChange={(event) => {
                const id = event.target.value;
                if (id) setEntries((current) => [...current, { regionId: id, sections: null }]);
              }}
            >
              <option value="">{t("transport.medley.chooseSong")}</option>
              {available.map((region) => (
                <option key={region.id} value={region.id}>
                  {region.name}
                </option>
              ))}
            </select>
          </label>
        ) : null}

        <div className="lt-song-info-fields">
          <label className="lt-song-info-field">
            <span>{t("transport.medley.keys")}</span>
            <select
              className="lt-pads-select"
              value={keyChoice}
              onChange={(event) => setKeyChoice(event.target.value as KeyChoice)}
            >
              {KEY_CHOICES.map((choice) => (
                <option key={choice} value={choice}>
                  {t(`transport.medley.key.${choice}`)}
                </option>
              ))}
            </select>
            <small>{t(`transport.medley.keyHint.${keyChoice}`)}</small>
          </label>

          <label className="lt-song-info-field">
            <span>{t("transport.medley.tempo")}</span>
            <select
              className="lt-pads-select"
              value={tempoChoice}
              onChange={(event) => setTempoChoice(event.target.value as TempoChoice)}
            >
              <option value="keep">{t("transport.medley.tempoKeep")}</option>
              <option value="first">
                {t("transport.medley.tempoFirst", { bpm: firstBpm ? formatTempoBpm(firstBpm) : "—" })}
              </option>
              <option value="custom">{t("transport.medley.tempoCustom")}</option>
            </select>
            {tempoChoice === "custom" ? (
              <input
                className="lt-pads-select"
                type="text"
                inputMode="decimal"
                placeholder="BPM"
                aria-label={t("transport.medley.tempoCustom")}
                value={customBpm}
                onChange={(event) => setCustomBpm(event.target.value.replace(/[^\d.,]/g, ""))}
              />
            ) : null}
            {tempoChoice !== "keep" ? <small>{t("transport.medley.tempoHint")}</small> : null}
          </label>
        </div>

        <label className="lt-song-info-field">
          <span>{t("transport.medley.crossfade")}</span>
          <input
            className="lt-pads-select"
            type="text"
            inputMode="decimal"
            placeholder="0"
            aria-label={t("transport.medley.crossfade")}
            value={crossfade}
            onChange={(event) => setCrossfade(event.target.value.replace(/[^\d.,]/g, ""))}
          />
          <small>{t("transport.medley.crossfadeHint")}</small>
        </label>

        <label className="lt-song-info-field">
          <span>{t("transport.medley.overlap")}</span>
          <input
            className="lt-pads-select"
            type="text"
            inputMode="decimal"
            placeholder="0"
            aria-label={t("transport.medley.overlap")}
            value={overlap}
            onChange={(event) => setOverlap(event.target.value.replace(/[^\d.,]/g, ""))}
          />
          <small>{t("transport.medley.overlapHint")}</small>
        </label>

        <label className="lt-song-info-never">
          <input type="checkbox" checked={closeGaps} onChange={(event) => setCloseGaps(event.target.checked)} />
          <span>{t("transport.medley.closeGaps")}</span>
        </label>

        {songs.length < 2 ? <p className="lt-guide-prompt-error">{t("transport.medley.needTwo")}</p> : null}
        {error ? (
          <p className="lt-guide-prompt-error" role="alert">
            {error.message}
            {error.detail ? (
              <>
                <br />
                <small>{t("transport.medley.errorDetail", { detail: error.detail })}</small>
              </>
            ) : null}
          </p>
        ) : null}

        <footer className="lt-update-modal-actions">
          <button type="button" className="lt-settings-modal-close" disabled={busy} onClick={close}>
            {t("transport.medley.cancel")}
          </button>
          <button
            type="button"
            className="lt-settings-modal-close lt-update-modal-primary"
            disabled={!canCreate}
            onClick={() => void create()}
          >
            {t("transport.medley.create")}
          </button>
        </footer>
      </div>
    </div>
  );
}
