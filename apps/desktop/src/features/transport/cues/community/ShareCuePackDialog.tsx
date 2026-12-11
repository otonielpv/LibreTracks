import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { useDismissOnBack } from "../../mobile/backNavigation";
import { useCueLibraryStore } from "../cueLibraryStore";
import type { CommunityHandlers } from "./communityHandlers";
import { useCommunityErrorText } from "./CommunityBrowser";
import { useCommunityStore } from "./communityStore";
import "./community.css";

/** «Compartir en la biblioteca…» sobre un pack local. Publica de inmediato. */
export function ShareCuePackDialog({ handlers }: { handlers: CommunityHandlers }) {
  const { t, i18n } = useTranslation();
  const target = useCommunityStore((state) => state.shareTarget);
  const set = useCommunityStore((state) => state.set);
  const pack = useCueLibraryStore((state) => state.data.packs.find((entry) => entry.id === target) ?? null);
  const errorText = useCommunityErrorText();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [author, setAuthor] = useState("");
  const [tags, setTags] = useState("");
  const [license, setLicense] = useState<"CC0" | "CC-BY-4.0">("CC-BY-4.0");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!pack) return;
    setName(pack.name);
    setDescription("");
    setTags("");
    set({ error: null, message: null });
    // Solo al abrir sobre otro pack.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target]);

  const close = () => set({ shareTarget: null, error: null });
  useDismissOnBack(close, Boolean(target));
  if (!target || !pack) return null;

  const submit = async () => {
    setBusy(true);
    const upload = await handlers.share(pack.id, {
      name: name.trim(),
      description: description.trim(),
      author: author.trim(),
      license,
      tags: tags.split(",").map((tag) => tag.trim().toLowerCase()).filter(Boolean),
      lang: i18n.language.slice(0, 2),
    });
    setBusy(false);
    if (upload) close();
  };

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign" role="dialog" aria-modal="true" aria-label={t("community.shareTitle")}>
        <h2>{t("community.shareTitle")}</h2>
        <p className="lt-community-warning" role="note">{t("community.shareNotice")}</p>
        {errorText ? <p role="alert">{errorText}</p> : null}
        <label className="lt-cue-field">
          <span>{t("community.shareName")}</span>
          <input value={name} maxLength={60} onChange={(event) => setName(event.target.value)} />
        </label>
        <label className="lt-cue-field">
          <span>{t("community.shareDescription")}</span>
          <input value={description} maxLength={500} onChange={(event) => setDescription(event.target.value)} />
        </label>
        <label className="lt-cue-field">
          <span>{t("community.shareAuthor")}</span>
          <input value={author} maxLength={40} onChange={(event) => setAuthor(event.target.value)} />
        </label>
        <label className="lt-cue-field">
          <span>{t("community.shareTags")}</span>
          <input value={tags} onChange={(event) => setTags(event.target.value)} />
        </label>
        <label className="lt-cue-field">
          <span>{t("community.shareLicense")}</span>
          <select value={license} onChange={(event) => setLicense(event.target.value as "CC0" | "CC-BY-4.0")}>
            <option value="CC-BY-4.0">{t("community.licenseBy")}</option>
            <option value="CC0">{t("community.licenseCc0")}</option>
          </select>
        </label>
        <p>{t("community.sharePreview", { cues: pack.items.length, rules: pack.rules.length })}</p>
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={close}>{t("community.cancel")}</button>
          <button type="button" className="is-primary" disabled={busy || !name.trim() || !author.trim()} onClick={() => void submit()}>
            {t("community.shareSubmit")}
          </button>
        </div>
      </div>
    </div>
  );
}
