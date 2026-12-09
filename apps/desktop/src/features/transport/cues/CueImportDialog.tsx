import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { openApplyCues } from "./applyCuesStore";
import { useCueImportStore } from "./cueImportStore";
import { useCueLibraryStore } from "./cueLibraryStore";

/** Lo leído de los ficheros: qué trae, qué se omitió, y dónde guardarlo. */
export function CueImportDialog() {
  const { t } = useTranslation();
  const request = useCueImportStore((state) => state.request);
  const close = useCueImportStore((state) => state.close);
  const handlers = useCueLibraryStore((state) => state.handlers);
  const [name, setName] = useState("");
  useEffect(() => setName(request?.defaultName ?? ""), [request]);
  if (!request) return null;
  const { preview, regionId } = request;
  const hasRules = preview.rules.length > 0;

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
          <input aria-label={t("cues.editor.name")} value={name} onChange={(event) => setName(event.target.value)} />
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
          {regionId && hasRules ? (
            <button
              type="button"
              className="is-primary"
              onClick={async () => {
                const pack = await save();
                if (pack) openApplyCues({ regionIds: [regionId], packId: pack.id });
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
