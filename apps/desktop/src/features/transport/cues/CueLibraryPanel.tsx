import { useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";

import type { CueEntryKind, CueItem, CuePack } from "../desktopApi";
import { editPackRules, openApplyCuesToAll } from "./applyCuesActions";
import { startCuePointerDrag } from "./cueDrop";
import { clearCueDropMarker, showCueDropMarker } from "./cueDropMarker";
import { pickCueFiles, previewCueFiles } from "./cueFiles";
import { resolveCueDropTarget, type TimelineDrop } from "./cueDropTarget";
import { useCueLibraryStore } from "./cueLibraryStore";
import { ReferenceCuesExport } from "../reference/ReferenceCuesExport";
import { CommunityBrowser } from "./community/CommunityBrowser";
import { useCommunityStore } from "./community/communityStore";
import { ShareCuePackDialog } from "./community/ShareCuePackDialog";
import { useCommunity } from "./community/useCommunity";
import "./cueLibrary.css";

type CueLibraryPanelProps = {
  /** Dónde cae un punto de la pantalla en el timeline (lo da el monolito). */
  resolveDrop: (clientX: number, clientY: number) => TimelineDrop;
  isMidiTrack: (trackId: string) => boolean;
};

const NO_GROUP = "";

function matches(text: string, query: string) {
  return text.toLowerCase().includes(query);
}

/** Pestaña «Cues» de la barra lateral: la biblioteca de cues de esta máquina. */
export function CueLibraryPanel({ resolveDrop, isMidiTrack }: CueLibraryPanelProps) {
  const { t } = useTranslation();
  const data = useCueLibraryStore((state) => state.data);
  const search = useCueLibraryStore((state) => state.search);
  const isLoading = useCueLibraryStore((state) => state.isLoading);
  const expanded = useCueLibraryStore((state) => state.expandedPackIds);
  const handlers = useCueLibraryStore((state) => state.handlers);
  const setSearch = useCueLibraryStore((state) => state.setSearch);
  const togglePack = useCueLibraryStore((state) => state.togglePack);
  const community = useCommunity();
  const communitySet = useCommunityStore((state) => state.set);

  useEffect(() => {
    void handlers?.load();
  }, [handlers]);

  const query = search.trim().toLowerCase();
  const groups = useMemo(() => {
    const byGroup = new Map<string, CueItem[]>();
    for (const item of data.items) {
      if (query && !matches(item.name, query) && !matches(item.group, query)) continue;
      const list = byGroup.get(item.group) ?? [];
      list.push(item);
      byGroup.set(item.group, list);
    }
    return [...byGroup.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [data.items, query]);
  const packs = data.packs.filter((pack) => !query || matches(pack.name, query));
  const isEmpty = data.items.length === 0 && data.packs.length === 0;

  function dragItem(event: React.PointerEvent<HTMLElement>, item: CueItem) {
    startCuePointerDrag({
      event,
      label: item.name,
      onHover: (x, y) => showCueDropMarker(resolveDrop(x, y), x, y, item.body.type === "midi", isMidiTrack),
      onEnd: clearCueDropMarker,
      onDrop: (x, y) => {
        const target = resolveCueDropTarget(item, resolveDrop(x, y), isMidiTrack);
        if (target) void handlers?.place([target.request], target.targetTrackId);
      },
    });
  }

  const rowActions = (kind: CueEntryKind, id: string, name: string, group: string) => (
    <span className="lt-cue-row-actions">
      <button type="button" aria-label={t("cues.rename")} title={t("cues.rename")} onClick={() => void handlers?.rename(kind, id, name)}>
        <span className="material-symbols-outlined">edit</span>
      </button>
      <button type="button" aria-label={t("cues.group")} title={t("cues.group")} onClick={() => void handlers?.setGroup(kind, id, group)}>
        <span className="material-symbols-outlined">folder</span>
      </button>
      <button type="button" aria-label={t("cues.exportAction")} title={t("cues.exportAction")} onClick={() => void handlers?.exportEntry(kind, id)}>
        <span className="material-symbols-outlined">ios_share</span>
      </button>
      <button type="button" aria-label={t("cues.duplicate")} title={t("cues.duplicate")} onClick={() => void handlers?.duplicate(kind, id)}>
        <span className="material-symbols-outlined">content_copy</span>
      </button>
      <button type="button" aria-label={t("cues.delete")} title={t("cues.delete")} onClick={() => void handlers?.remove(kind, id)}>
        <span className="material-symbols-outlined">delete</span>
      </button>
    </span>
  );

  const itemRow = (item: CueItem) => (
    <li key={item.id} className="lt-cue-row" data-cue-kind={item.body.type}>
      <span
        className="lt-cue-row-grip"
        role="button"
        tabIndex={0}
        aria-label={t("cues.dragAria", { name: item.name })}
        onPointerDown={(event) => dragItem(event, item)}
      >
        <span className="material-symbols-outlined" aria-hidden="true">
          {item.body.type === "midi" ? "piano" : "bolt"}
        </span>
        <span className="lt-cue-row-name">{item.name}</span>
      </span>
      {rowActions("item", item.id, item.name, item.group)}
    </li>
  );

  const packBlock = (pack: CuePack) => {
    const open = expanded.includes(pack.id);
    return (
      <li key={pack.id} className="lt-cue-pack">
        <div className="lt-cue-row">
          <button
            type="button"
            className="lt-cue-row-grip"
            aria-expanded={open}
            onClick={() => togglePack(pack.id)}
          >
            <span className="material-symbols-outlined" aria-hidden="true">
              {open ? "expand_more" : "chevron_right"}
            </span>
            <span className="lt-cue-row-name">{pack.name}</span>
            <span className="lt-cue-row-count">{pack.items.length}</span>
          </button>
          <span className="lt-cue-row-actions">
            <button type="button" aria-label={t("cues.editor.edit")} title={t("cues.editor.edit")} onClick={() => editPackRules(pack.id)}>
              <span className="material-symbols-outlined">tune</span>
            </button>
            <button
              type="button"
              aria-label={t("community.share")}
              title={t("community.share")}
              onClick={() => communitySet({ shareTarget: pack.id })}
            >
              <span className="material-symbols-outlined">cloud_upload</span>
            </button>
            <button type="button" aria-label={t("cues.apply.toAll")} title={t("cues.apply.toAll")} onClick={() => openApplyCuesToAll(pack.id)}>
              <span className="material-symbols-outlined">playlist_add_check</span>
            </button>
          </span>
          {rowActions("pack", pack.id, pack.name, "")}
        </div>
        {open ? (
          <ul className="lt-cue-list lt-cue-pack-items">{pack.items.map(itemRow)}</ul>
        ) : null}
      </li>
    );
  };

  return (
    <aside className="lt-library-panel lt-cue-library" aria-label={t("cues.title")}>
      <div className="lt-library-panel-header">
        <div>
          <span className="lt-library-panel-eyebrow">{t("cues.eyebrow")}</span>
          <h2>{t("cues.title")}</h2>
        </div>
        <input
          type="search"
          className="lt-cue-search"
          value={search}
          placeholder={t("cues.search")}
          aria-label={t("cues.search")}
          onChange={(event) => setSearch(event.target.value)}
        />
        <button
          type="button"
          className="lt-folder-library-add"
          onClick={() => void pickCueFiles().then((paths) => previewCueFiles(paths))}
        >
          {t("cues.import.button")}
        </button>
        <button type="button" className="lt-folder-library-add" onClick={() => communitySet({ browserOpen: true })}>
          {t("community.open")}
        </button>
        <div className="lt-cue-reference-export"><ReferenceCuesExport /></div>
      </div>
      <div className="lt-cue-body">
        {isLoading && isEmpty ? <p className="lt-cue-empty">{t("cues.loading")}</p> : null}
        {!isLoading && isEmpty ? (
          <div className="lt-cue-empty">
            <p>{t("cues.emptyTitle")}</p>
            <p>{t("cues.emptyHelp")}</p>
          </div>
        ) : null}
        {packs.length > 0 ? (
          <section>
            <h3 className="lt-cue-group">{t("cues.packs")}</h3>
            <ul className="lt-cue-list">{packs.map(packBlock)}</ul>
          </section>
        ) : null}
        {groups.map(([group, items]) => (
          <section key={group || "__none"}>
            <h3 className="lt-cue-group">{group === NO_GROUP ? t("cues.noGroup") : group}</h3>
            <ul className="lt-cue-list">{items.map(itemRow)}</ul>
          </section>
        ))}
      </div>
      <CommunityBrowser handlers={community} />
      <ShareCuePackDialog handlers={community} />
    </aside>
  );
}
