import { useState, type ReactNode, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import type { SongRegionSummary, TransportSnapshot } from "@libretracks/shared/models";

import {
  junctionBefore,
  planJunctionChange,
  runJunctionOp,
  runShapeOp,
  type JunctionMode,
} from "./songJunction";
import {
  CROSSFADE_CURVES,
  CROSSING_PRESETS,
  crossfadeCurvePaths,
  shapeOf,
  type CrossfadeShapeValue,
} from "./crossfadeCurve";
import { formatCrossfadeSeconds } from "./crossfadeWindows";
import { PopoverShell } from "../panels/PopoverShell";

const STEP_SECONDS = 0.5;
const PRESETS = [2, 4, 8];

const CURVE_LABEL_KEY = {
  equalPower: "curveEqualPower",
  linear: "curveLinear",
  sCurve: "curveSCurve",
} as const;
const CURVE_HINT_KEY = {
  equalPower: "curveHintEqualPower",
  linear: "curveHintLinear",
  sCurve: "curveHintSCurve",
} as const;
const CROSSING_OPTIONS = [
  { key: "crossingEarly", value: CROSSING_PRESETS.early },
  { key: "crossingCentre", value: CROSSING_PRESETS.centre },
  { key: "crossingLate", value: CROSSING_PRESETS.late },
] as const;

type Props = {
  regions: readonly SongRegionSummary[];
  incomingId: string;
  /** El enlace (chip) que lo abrió: el menú se ancla a él, fuera de la franja
   * con scroll (que lo recortaría), y se cierra al tocar fuera o con «atrás». */
  anchorRef: RefObject<HTMLButtonElement | null>;
  /** Crossfade global (Ajustes); 0 = sin valor, se propone 4 s. */
  defaultSeconds: number;
  onSnapshotApplied: (snapshot: TransportSnapshot) => void;
  onClose: () => void;
  /** Lo que se hace entre canciones sueltas (corte/fade, vamp): solo con «Parar». */
  stopOptions?: ReactNode;
};

/**
 * Menú de UNA unión del Setlist (el enlace entre dos tarjetas): Parar, Seguir
 * (medley) o Crossfade con sus segundos. Cada cambio es un comando y un
 * deshacer; la lógica está en `songJunction.ts`, igual que el arrastre de la
 * DAW (crossfade ⇒ medley).
 */
export function SetlistJunctionMenu({
  regions,
  incomingId,
  anchorRef,
  defaultSeconds,
  onSnapshotApplied,
  onClose,
  stopOptions,
}: Props) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const junction = junctionBefore(regions, incomingId);
  if (!junction) return null;

  const proposed = junction.seconds > 0 ? junction.seconds : defaultSeconds > 0 ? defaultSeconds : 4;
  const apply = async (mode: JunctionMode, seconds = proposed) => {
    const op = planJunctionChange(junction, mode, seconds);
    if (!op || busy) return;
    setBusy(true);
    setError(null);
    try {
      onSnapshotApplied(await runJunctionOp(op));
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setBusy(false);
    }
  };
  const shape = shapeOf(junction.incoming);
  const applyShape = async (next: CrossfadeShapeValue) => {
    if (busy || (next.curve === shape.curve && Math.abs(next.crossing - shape.crossing) < 1e-3)) return;
    setBusy(true);
    setError(null);
    try {
      onSnapshotApplied(await runShapeOp(junction.incoming.id, next.curve, next.crossing));
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setBusy(false);
    }
  };
  const customCrossing = !CROSSING_OPTIONS.some((option) => Math.abs(option.value - shape.crossing) < 0.005);
  const paths = crossfadeCurvePaths(shape);
  const canCrossfade = junction.maxSeconds > 0;
  const modes: { mode: JunctionMode; label: string; icon: string }[] = [
    { mode: "stop", label: t("setlistView.songs.junction.stop"), icon: "pause" },
    { mode: "medley", label: t("setlistView.songs.junction.medley"), icon: "link" },
    { mode: "crossfade", label: t("setlistView.songs.junction.crossfade"), icon: "join_inner" },
  ];

  return (
    <PopoverShell
      open
      anchorRef={anchorRef}
      className="lt-setlist-junction-popover"
      ariaLabel={t("setlistView.songs.junction.title", {
        from: junction.outgoing.name,
        to: junction.incoming.name,
      })}
      onClose={onClose}
    >
      <div className="lt-setlist-junction-menu" aria-busy={busy}>
      <div className="lt-setlist-junction-head">
        <span className="lt-setlist-junction-names">
          {junction.outgoing.name} → {junction.incoming.name}
        </span>
        <button
          type="button"
          className="lt-setlist-junction-close"
          aria-label={t("setlistView.songs.junction.close")}
          onClick={onClose}
        >
          <span className="material-symbols-outlined" aria-hidden="true">close</span>
        </button>
      </div>
      {modes.map(({ mode, label, icon }) => (
        <button
          key={mode}
          type="button"
          role="menuitemradio"
          aria-checked={junction.mode === mode}
          className={junction.mode === mode ? "is-active" : ""}
          disabled={busy || (mode === "crossfade" && !canCrossfade)}
          onClick={() => void apply(mode)}
        >
          <span className="material-symbols-outlined" aria-hidden="true">{icon}</span>
          {label}
        </button>
      ))}
      {!canCrossfade ? (
        <p className="lt-setlist-junction-hint">{t("setlistView.songs.junction.noRoom")}</p>
      ) : null}
      {junction.mode === "crossfade" ? (
        <div className="lt-setlist-junction-seconds">
          <button
            type="button"
            aria-label={t("setlistView.songs.junction.less")}
            disabled={busy || junction.seconds - STEP_SECONDS < 0.5}
            onClick={() => void apply("crossfade", junction.seconds - STEP_SECONDS)}
          >
            −
          </button>
          <output aria-live="polite">{formatCrossfadeSeconds(junction.seconds)} s</output>
          <button
            type="button"
            aria-label={t("setlistView.songs.junction.more")}
            disabled={busy || junction.seconds + STEP_SECONDS > junction.maxSeconds + 1e-6}
            onClick={() => void apply("crossfade", junction.seconds + STEP_SECONDS)}
          >
            +
          </button>
          {PRESETS.filter((value) => value <= junction.maxSeconds).map((value) => (
            <button
              key={value}
              type="button"
              className={Math.abs(value - junction.seconds) < 1e-3 ? "is-active" : ""}
              disabled={busy}
              onClick={() => void apply("crossfade", value)}
            >
              {value} s
            </button>
          ))}
        </div>
      ) : null}
      {junction.mode === "crossfade" ? (
        <div className="lt-setlist-junction-shape">
          <svg
            className="lt-setlist-junction-curves"
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <path className="is-outgoing" d={paths.outgoing} vectorEffect="non-scaling-stroke" />
            <path className="is-incoming" d={paths.incoming} vectorEffect="non-scaling-stroke" />
          </svg>
          <span className="lt-setlist-junction-group-title">
            {t("setlistView.songs.junction.curve")}
          </span>
          <div role="radiogroup" aria-label={t("setlistView.songs.junction.curve")} className="lt-setlist-junction-group">
            {CROSSFADE_CURVES.map((curve) => (
              <button
                key={curve}
                type="button"
                role="radio"
                aria-checked={shape.curve === curve}
                className={shape.curve === curve ? "is-active" : ""}
                disabled={busy}
                onClick={() => void applyShape({ curve, crossing: shape.crossing })}
              >
                {t(`setlistView.songs.junction.${CURVE_LABEL_KEY[curve]}`)}
              </button>
            ))}
          </div>
          <span className="lt-setlist-junction-group-title">
            {t("setlistView.songs.junction.crossing")}
            {customCrossing ? ` ${Math.round(shape.crossing * 100)} %` : ""}
          </span>
          <div role="radiogroup" aria-label={t("setlistView.songs.junction.crossing")} className="lt-setlist-junction-group">
            {CROSSING_OPTIONS.map((option) => {
              const active = Math.abs(option.value - shape.crossing) < 0.005;
              return (
                <button
                  key={option.key}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={active ? "is-active" : ""}
                  disabled={busy}
                  onClick={() => void applyShape({ curve: shape.curve, crossing: option.value })}
                >
                  {t(`setlistView.songs.junction.${option.key}`)}
                </button>
              );
            })}
          </div>
          <p className="lt-setlist-junction-hint">
            {t(`setlistView.songs.junction.${CURVE_HINT_KEY[shape.curve]}`)}
          </p>
        </div>
      ) : null}
      {junction.mode === "stop" && stopOptions ? (
        <div className="lt-setlist-junction-stop">
          <span className="lt-setlist-junction-hint">{t("setlistView.songs.junction.stopHint")}</span>
          {stopOptions}
        </div>
      ) : null}
      {error ? <p className="lt-setlist-junction-error" role="alert">{error}</p> : null}
      </div>
    </PopoverShell>
  );
}
