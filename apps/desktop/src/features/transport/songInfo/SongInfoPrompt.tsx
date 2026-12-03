import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getEffectiveBpmAt, SONG_KEY_OPTIONS, type SongRegionSummary, type SongView } from "@libretracks/shared/models";

import { getSongView, setSongRegionInfo } from "../desktopApi";
import { useSongStore } from "../songStore";
import { openSongAnalysis } from "../songAnalysis/songAnalysisStore";
import { parseTimeSignatureDraft } from "../tempo/tempoFieldInput";
import { formatTempoBpm } from "../tempo/tempoEnvelope";
import { solfegeOf, songInfoTarget, useSongInfoStore } from "./songInfoStore";

const MAJOR_KEYS = SONG_KEY_OPTIONS.filter((key) => !key.endsWith("m"));
const MINOR_KEYS = SONG_KEY_OPTIONS.filter((key) => key.endsWith("m"));

/** El compás que rige al arrancar la canción. */
function signatureAt(song: SongView, seconds: number): string {
  const markers = [...(song.timeSignatureMarkers ?? [])]
    .filter((marker) => marker.startSeconds <= seconds + 1e-3)
    .sort((a, b) => b.startSeconds - a.startSeconds);
  return markers[0]?.signature ?? song.timeSignature ?? "4/4";
}

/**
 * «Datos de la canción»: al cargar una canción sin escala, pregunta su tempo,
 * su compás y su escala (mayor o menor), los de la grabación. Con la escala
 * se sabe desde dónde se transpone; el tempo y el compás ponen la cuadrícula
 * en su pulso. También deja analizarlo automáticamente (la herramienta de
 * siempre) o dejarlo para más tarde.
 */
export function SongInfoPrompt() {
  const song = useSongStore((state) => state.song);
  const dismissed = useSongInfoStore((state) => state.dismissed);
  const never = useSongInfoStore((state) => state.never);
  const forcedRegionId = useSongInfoStore((state) => state.forcedRegionId);
  const baselineSongId = useSongInfoStore((state) => state.baselineSongId);
  const baselineRegionIds = useSongInfoStore((state) => state.baselineRegionIds);
  const noteSession = useSongInfoStore((state) => state.noteSession);
  useEffect(() => noteSession(song), [noteSession, song]);
  const region = songInfoTarget(song, {
    dismissed,
    never,
    forcedRegionId,
    baselineSongId,
    baselineRegionIds,
  });

  if (!song || !region) return null;
  return <SongInfoDialog key={region.id} song={song} region={region} />;
}

function SongInfoDialog({ song, region }: { song: SongView; region: SongRegionSummary }) {
  const { t } = useTranslation();
  const dismiss = useSongInfoStore((state) => state.dismiss);
  const setNever = useSongInfoStore((state) => state.setNever);
  const closeForced = useSongInfoStore((state) => state.closeForced);
  const forced = useSongInfoStore((state) => state.forcedRegionId === region.id);

  const [bpmDraft, setBpmDraft] = useState(() =>
    formatTempoBpm(getEffectiveBpmAt(song, region.startSeconds + 0.001)),
  );
  const [signatureDraft, setSignatureDraft] = useState(() => signatureAt(song, region.startSeconds));
  const [key, setKey] = useState(region.key ?? "");
  const [neverAgain, setNeverAgain] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => setError(null), [bpmDraft, signatureDraft, key]);

  const bpm = Number(bpmDraft.replace(",", "."));
  const bpmValid = Number.isFinite(bpm) && bpm >= 20 && bpm <= 300;
  const signature = parseTimeSignatureDraft(signatureDraft);

  const finish = () => {
    if (neverAgain) setNever(true);
    dismiss(region.id);
    if (forced) closeForced();
  };

  const save = async () => {
    if (!bpmValid || !signature) {
      setError(t("transport.songInfo.invalid"));
      return;
    }
    setBusy(true);
    try {
      await setSongRegionInfo(region.id, {
        // Con warp el tempo original ya está fijado: no se toca aquí.
        bpm: region.warpEnabled ? null : bpm,
        signature,
        key: key || null,
      });
      useSongStore.getState().setSong(await getSongView());
      finish();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="lt-modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="lt-song-info-title">
      <div className="lt-settings-modal lt-settings-modal--compact">
        <header className="lt-settings-modal-header">
          <div>
            <h2 id="lt-song-info-title">{t("transport.songInfo.title", { song: region.name })}</h2>
            <p>{t("transport.songInfo.body")}</p>
          </div>
        </header>

        <div className="lt-song-info-fields">
          <label className="lt-song-info-field">
            <span>{t("transport.songInfo.tempo")}</span>
            <input
              className="lt-pads-select"
              type="text"
              inputMode="decimal"
              value={bpmDraft}
              disabled={region.warpEnabled}
              onChange={(event) => setBpmDraft(event.target.value.replace(/[^\d.,]/g, ""))}
            />
            {region.warpEnabled ? <small>{t("transport.songInfo.tempoWarped")}</small> : null}
          </label>

          <label className="lt-song-info-field">
            <span>{t("transport.songInfo.signature")}</span>
            <select
              className="lt-pads-select"
              value={signatureDraft}
              onChange={(event) => setSignatureDraft(event.target.value)}
            >
              {[...new Set([signatureDraft, "4/4", "3/4", "2/4", "6/8", "12/8", "5/4", "7/8"])].map(
                (value) => (
                  <option key={value} value={value}>
                    {value}
                  </option>
                ),
              )}
            </select>
          </label>

          <label className="lt-song-info-field">
            <span>{t("transport.songInfo.key")}</span>
            <select
              className="lt-pads-select"
              aria-label={t("transport.songInfo.key")}
              value={key}
              onChange={(event) => setKey(event.target.value)}
            >
              <option value="">{t("transport.songInfo.keyUnknown")}</option>
              <optgroup label={t("transport.songInfo.major")}>
                {MAJOR_KEYS.map((value) => (
                  <option key={value} value={value}>
                    {value} — {solfegeOf(value)} {t("transport.songInfo.majorShort")}
                  </option>
                ))}
              </optgroup>
              <optgroup label={t("transport.songInfo.minor")}>
                {MINOR_KEYS.map((value) => (
                  <option key={value} value={value}>
                    {value} — {solfegeOf(value)} {t("transport.songInfo.minorShort")}
                  </option>
                ))}
              </optgroup>
            </select>
          </label>
        </div>

        {error ? <p className="lt-guide-prompt-error">{error}</p> : null}

        <label className="lt-song-info-never">
          <input
            type="checkbox"
            checked={neverAgain}
            onChange={(event) => setNeverAgain(event.target.checked)}
          />
          <span>{t("transport.songInfo.never")}</span>
        </label>

        <footer className="lt-update-modal-actions">
          <button
            type="button"
            className="lt-settings-modal-close"
            disabled={busy}
            onClick={() => {
              finish();
              openSongAnalysis({ regionId: region.id, regionName: region.name });
            }}
          >
            {t("transport.songInfo.analyze")}
          </button>
          <button type="button" className="lt-settings-modal-close" disabled={busy} onClick={finish}>
            {t("transport.songInfo.later")}
          </button>
          <button
            type="button"
            className="lt-settings-modal-close lt-update-modal-primary"
            disabled={busy || !bpmValid || !signature}
            onClick={() => void save()}
            autoFocus
          >
            {t("transport.songInfo.save")}
          </button>
        </footer>
      </div>
    </div>
  );
}
