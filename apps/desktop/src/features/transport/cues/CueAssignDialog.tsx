import { useEffect, useState } from "react";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useTranslation } from "react-i18next";

import { getPadsCatalog, type CueAssignment, type CueUnresolvedReport, type TrackSummary } from "../desktopApi";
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
  /** Escenas de mezcla de la sesión: lo que se puede elegir para una escena. */
  scenes?: { id: string; name: string }[];
  /** Si se da, se pregunta por esto en lugar de por la colocación en curso. */
  unresolved?: CueUnresolvedReport[];
  /** Quien llama al reenviar: cada decisión es `choice` (pista) o `null` (omitir). */
  onConfirm: (assignments: CueAssignment[]) => void;
  onCancel: () => void;
};

/**
 * Diálogo «Asignar» (D5): por cada referencia que no casó con nada de la
 * canción, elegir una pista de la sesión (se recuerda como alias) u omitir la
 * acción. Las marcas y canciones solo se pueden omitir; las escenas y los pads se eligen entre los que ya existen. Se
 * reutiliza tal cual en el editor de reglas.
 */
export function CueAssignDialog({ tracks, scenes = [], unresolved, onConfirm, onCancel }: CueAssignDialogProps) {
  const { t } = useTranslation();
  const pending = useCueLibraryStore((state) => state.pending);
  const [choices, setChoices] = useState<Record<string, string>>({});
  useEffect(() => setChoices({}), [pending, unresolved]);
  const reports = unresolved ?? pending?.unresolved;
  const needsPads = !!reports?.some((report) => report.kind === "pad");
  const [pads, setPads] = useState<{ id: string; name: string }[]>([]);
  useEffect(() => {
    if (!needsPads) return;
    let live = true;
    void getPadsCatalog()
      .then((catalog) => live && setPads(catalog.pads.filter((pad) => pad.installed)))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [needsPads]);
  useDismissOnBack(onCancel, Boolean(reports));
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
                  {(report.kind === "track" ? tracks : report.kind === "scene" ? scenes : report.kind === "pad" ? pads : []).map(
                    (option) => (
                      <option key={option.id} value={option.id}>
                        {option.name}
                      </option>
                    ),
                  )}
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
