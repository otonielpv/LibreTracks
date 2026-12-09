import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import type { CueAssignment, CueUnresolvedReport, TrackSummary } from "../desktopApi";
import { useCueLibraryStore } from "./cueLibraryStore";

/** Un valor de desplegable: «omitir» o el id de una pista elegida. */
const OMIT = "__omit__";

/** Una pregunta por (tipo, nombre), no una por elemento. */
function distinct(unresolved: CueUnresolvedReport[]) {
  const seen = new Map<string, CueUnresolvedReport>();
  for (const report of unresolved) {
    const key = `${report.kind}:${report.name.trim().toLowerCase()}`;
    if (!seen.has(key)) seen.set(key, report);
  }
  return [...seen.entries()];
}

type CueAssignDialogProps = {
  tracks: TrackSummary[];
  /** Si se da, se pregunta por esto en lugar de por la colocación en curso. */
  unresolved?: CueUnresolvedReport[];
  /** Quien llama al reenviar: cada decisión es `choice` (pista) o `null` (omitir). */
  onConfirm: (assignments: CueAssignment[]) => void;
  onCancel: () => void;
};

/**
 * Diálogo «Asignar» (D5): por cada referencia que no casó con nada de la
 * canción, elegir una pista de la sesión (se recuerda como alias) u omitir la
 * acción. Las marcas, canciones, escenas y pads solo se pueden omitir. Se
 * reutiliza tal cual en el editor de reglas.
 */
export function CueAssignDialog({ tracks, unresolved, onConfirm, onCancel }: CueAssignDialogProps) {
  const { t } = useTranslation();
  const pending = useCueLibraryStore((state) => state.pending);
  const [choices, setChoices] = useState<Record<string, string>>({});
  useEffect(() => setChoices({}), [pending, unresolved]);
  const reports = unresolved ?? pending?.unresolved;
  if (!reports) return null;

  const questions = distinct(reports);
  const confirm = () =>
    onConfirm(
      questions.map(([key, report]) => {
        const choice = choices[key] ?? OMIT;
        return {
          kind: report.kind,
          name: report.name,
          choice: choice === OMIT ? null : choice,
        };
      }),
    );

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={t("cues.assign.title")}>
        <h2>{t("cues.assign.title")}</h2>
        <p>{t("cues.assign.help")}</p>
        <ul>
          {questions.map(([key, report]) => (
            <li key={key}>
              <label>
                <span>{t(`cues.assign.kind.${report.kind}`, { name: report.name })}</span>
                <select
                  value={choices[key] ?? OMIT}
                  onChange={(event) => setChoices((current) => ({ ...current, [key]: event.target.value }))}
                >
                  <option value={OMIT}>{t("cues.assign.omit")}</option>
                  {report.kind === "track"
                    ? tracks.map((track) => (
                        <option key={track.id} value={track.id}>
                          {track.name}
                        </option>
                      ))
                    : null}
                </select>
              </label>
            </li>
          ))}
        </ul>
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={onCancel}>
            {t("cues.assign.cancel")}
          </button>
          <button type="button" className="is-primary" onClick={confirm}>
            {t("cues.assign.confirm")}
          </button>
        </div>
      </div>
    </div>
  );
}
