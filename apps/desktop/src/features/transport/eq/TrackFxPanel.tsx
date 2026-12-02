import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TrackCompressor, TrackEq, TrackReverb } from "@libretracks/shared/models";
import { DEFAULT_TRACK_COMPRESSOR, DEFAULT_TRACK_REVERB } from "@libretracks/shared/eq/trackEqModel";

type Slider = {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  format: (value: number) => string;
  /** Mientras se arrastra: se oye, no se guarda. */
  onLive: (value: number) => void;
  /** Al soltar: se guarda (un deshacer). */
  onCommit: (value: number) => void;
};

function FxSlider({ label, value, min, max, step, format, onLive, onCommit }: Slider) {
  const [draft, setDraft] = useState(value);
  const [dirty, setDirty] = useState(false);
  useEffect(() => {
    if (!dirty) setDraft(value);
  }, [value, dirty]);
  const finish = () => {
    if (!dirty) return;
    setDirty(false);
    onCommit(draft);
  };
  return (
    <label className="lt-fx-slider">
      <span className="lt-fx-slider-label">{label}</span>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={draft}
        aria-label={label}
        onChange={(event) => {
          const next = Number(event.target.value);
          setDraft(next);
          setDirty(true);
          onLive(next);
        }}
        onPointerUp={finish}
        onKeyUp={finish}
        onBlur={finish}
      />
      <span className="lt-fx-slider-value">{format(draft)}</span>
    </label>
  );
}

const percent = (value: number) => `${Math.round(value * 100)} %`;

/**
 * Compresor y reverb de la pista, bajo las bandas del EQ (solo en la vista
 * DAW). Cada cambio se guarda como el resto del EQ (un deshacer) y suena en
 * todas las vistas.
 */
export function TrackFxPanel({
  eq,
  commit,
  live,
}: {
  eq: TrackEq;
  commit: (next: TrackEq) => void;
  live: (next: TrackEq) => void;
}) {
  const { t } = useTranslation();
  const compressor = eq.compressor ?? null;
  const reverb = eq.reverb ?? null;

  const withCompressor = (patch: Partial<TrackCompressor>): TrackEq => ({
    ...eq,
    compressor: { ...DEFAULT_TRACK_COMPRESSOR, ...compressor, ...patch },
  });
  const withReverb = (patch: Partial<TrackReverb>): TrackEq => ({
    ...eq,
    reverb: { ...DEFAULT_TRACK_REVERB, ...reverb, ...patch },
  });
  const setCompressor = (patch: Partial<TrackCompressor>) => commit(withCompressor(patch));
  const setReverb = (patch: Partial<TrackReverb>) => commit(withReverb(patch));
  /** Los dos callbacks de un deslizador de `field`. */
  const comp = <K extends keyof TrackCompressor>(field: K) => ({
    onLive: (value: number) => live(withCompressor({ [field]: value } as Partial<TrackCompressor>)),
    onCommit: (value: number) => setCompressor({ [field]: value } as Partial<TrackCompressor>),
  });
  const rev = <K extends keyof TrackReverb>(field: K) => ({
    onLive: (value: number) => live(withReverb({ [field]: value } as Partial<TrackReverb>)),
    onCommit: (value: number) => setReverb({ [field]: value } as Partial<TrackReverb>),
  });

  return (
    <div className="lt-fx-panel">
      <section className="lt-fx-unit" aria-label={t("eq.fx.compressor")}>
        <label className="lt-fx-unit-head">
          <input
            type="checkbox"
            checked={Boolean(compressor?.enabled)}
            onChange={(event) => setCompressor({ enabled: event.target.checked })}
          />
          <span>{t("eq.fx.compressor")}</span>
        </label>
        {compressor?.enabled ? (
          <div className="lt-fx-sliders">
            <FxSlider
              label={t("eq.fx.threshold")}
              value={compressor.thresholdDb}
              min={-60}
              max={0}
              step={0.5}
              format={(v) => `${v.toFixed(1)} dB`}
              {...comp("thresholdDb")}
            />
            <FxSlider
              label={t("eq.fx.ratio")}
              value={compressor.ratio}
              min={1}
              max={20}
              step={0.5}
              format={(v) => `${v.toFixed(1)}:1`}
              {...comp("ratio")}
            />
            <FxSlider
              label={t("eq.fx.attack")}
              value={compressor.attackMs}
              min={0.1}
              max={200}
              step={0.1}
              format={(v) => `${v.toFixed(1)} ms`}
              {...comp("attackMs")}
            />
            <FxSlider
              label={t("eq.fx.release")}
              value={compressor.releaseMs}
              min={10}
              max={2000}
              step={5}
              format={(v) => `${Math.round(v)} ms`}
              {...comp("releaseMs")}
            />
            <FxSlider
              label={t("eq.fx.makeup")}
              value={compressor.makeupDb}
              min={0}
              max={24}
              step={0.5}
              format={(v) => `+${v.toFixed(1)} dB`}
              {...comp("makeupDb")}
            />
          </div>
        ) : null}
      </section>

      <section className="lt-fx-unit" aria-label={t("eq.fx.reverb")}>
        <label className="lt-fx-unit-head">
          <input
            type="checkbox"
            checked={Boolean(reverb?.enabled)}
            onChange={(event) => setReverb({ enabled: event.target.checked })}
          />
          <span>{t("eq.fx.reverb")}</span>
        </label>
        {reverb?.enabled ? (
          <div className="lt-fx-sliders">
            <FxSlider
              label={t("eq.fx.mix")}
              value={reverb.mix}
              min={0}
              max={1}
              step={0.01}
              format={percent}
              {...rev("mix")}
            />
            <FxSlider
              label={t("eq.fx.size")}
              value={reverb.size}
              min={0}
              max={1}
              step={0.01}
              format={percent}
              {...rev("size")}
            />
            <FxSlider
              label={t("eq.fx.damping")}
              value={reverb.damping}
              min={0}
              max={1}
              step={0.01}
              format={percent}
              {...rev("damping")}
            />
          </div>
        ) : null}
      </section>
    </div>
  );
}
