import { ScrollHint } from "../../../shared/scrollHint/ScrollHint";
import { VideoLibrarySection } from "../video/VideoLibrarySection";
import { useVideoStore } from "../video/videoStore";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { TOUR_TARGETS } from "../../tutorial/tourTargets";

import {
  isMobileApp,
  type LibraryImportProgressEvent,
  type VideoAssetSummary,
} from "../desktopApi";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useViewportClampedMenu } from "../hooks/useViewportClampedMenu";
import { DRAG_THRESHOLD_PX } from "../constants";
import { getPendingClipLabel, type PendingLibraryAssetSummary } from "./pendingAudioImports";
import { clientToZoomedCoords } from "../../../shared/uiZoom";
import { useTouchContextMenu } from "../timeline/useTouchContextMenu";
import { formatUserFacingError } from "../errors/formatTransportError";

type ContextMenuAction = {
  label: string;
  disabled?: boolean;
  onSelect: () => void;
};

type ContextMenuState = {
  x: number;
  y: number;
  title: string;
  actions: ContextMenuAction[];
} | null;

type LibrarySidebarPanelProps = {
  assets: PendingLibraryAssetSummary[];
  folders: string[];
  isLoading: boolean;
  isImporting: boolean;
  importProgress: LibraryImportProgressEvent | null;
  deletingFilePath: string | null;
  canImport: boolean;
  dragTargetFolderPath?: string | null;
  onPointerDragStart?: (args: {
    payload: Array<{ file_path: string; durationSeconds: number }>;
    origin: { x: number; y: number };
    current: { x: number; y: number };
    /** Present when the drag started from a folder header: the timeline drop
     * then creates a song named after it instead of loose clips. */
    folderName?: string;
  }) => void;
  onLocateAsset?: (filePath: string) => void;
  onImport: () => void;
  onCreateFolder: () => void;
  onMoveAssetsToFolder: (filePaths: string[], folderPath: string | null) => void;
  onRenameFolder: (folderPath: string) => void;
  onDeleteFolder: (folderPath: string) => void;
  onDeleteRequested: (assets: PendingLibraryAssetSummary[]) => void;
  /** Android: the selection action bar's "Add to timeline" — pointer-drag to
   * the timeline isn't viable on touch, so multi-select + one tap replaces it. */
  onAddSelectionToTimeline?: (assets: PendingLibraryAssetSummary[]) => void;
  /** "Una carpeta, una canción": deja los audios de la carpeta en pistas nuevas
   * y los envuelve en una región con su nombre. En escritorio esto se hace
   * arrastrando la cabecera de la carpeta al timeline; en móvil no hay arrastre
   * viable (pelea con el desplazamiento táctil), así que el mismo trabajo entra
   * por el menú. Se ofrece en ambas plataformas: en escritorio también es útil
   * cuando el timeline no está a la vista. */
  onAddFolderToTimeline?: (
    folderPath: string | null,
    assets: PendingLibraryAssetSummary[],
  ) => void;
  /** "Organise by song": the unfiled audio goes into one folder per song. */
  onOrganizeBySong?: () => void;
};

function formatAssetDuration(durationSeconds: number) {
  const safeDuration = Math.max(0, durationSeconds);
  const minutes = Math.floor(safeDuration / 60);
  const seconds = Math.floor(safeDuration % 60);
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

export function LibrarySidebarPanel({
  assets,
  folders,
  isLoading,
  isImporting,
  importProgress,
  deletingFilePath,
  canImport,
  dragTargetFolderPath,
  onPointerDragStart,
  onLocateAsset,
  onImport,
  onCreateFolder,
  onMoveAssetsToFolder,
  onRenameFolder,
  onDeleteFolder,
  onDeleteRequested,
  onAddSelectionToTimeline,
  onAddFolderToTimeline,
  onOrganizeBySong,
}: LibrarySidebarPanelProps) {
  const { t } = useTranslation();
  const [selectedAssetPaths, setSelectedAssetPaths] = useState<string[]>([]);
  const [contextMenu, setContextMenu] = useState<ContextMenuState>(null);
  // Persisted set of folder paths the user has collapsed. We store only
  // the collapsed ones so freshly-created folders default to expanded
  // without having to seed them. The empty string represents the root
  // group. Persistence is plain localStorage — Zustand would be
  // overkill for a single boolean per folder.
  const [collapsedFolderPaths, setCollapsedFolderPaths] = useState<
    Set<string>
  >(() => {
    if (typeof window === "undefined") return new Set();
    try {
      const raw = window.localStorage.getItem(
        "libretracks.library.collapsedFolders",
      );
      if (!raw) return new Set();
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? new Set(parsed as string[]) : new Set();
    } catch {
      return new Set();
    }
  });
  useEffect(() => {
    if (typeof window === "undefined") return;
    try {
      window.localStorage.setItem(
        "libretracks.library.collapsedFolders",
        JSON.stringify(Array.from(collapsedFolderPaths)),
      );
    } catch {
      // Quota / private-mode → just lose persistence this session.
    }
  }, [collapsedFolderPaths]);
  const setFolderCollapsed = useCallback(
    (folderPath: string, collapsed: boolean) => {
      setCollapsedFolderPaths((current) => {
        const isCurrentlyCollapsed = current.has(folderPath);
        if (isCurrentlyCollapsed === collapsed) return current;
        const next = new Set(current);
        if (collapsed) {
          next.add(folderPath);
        } else {
          next.delete(folderPath);
        }
        return next;
      });
    },
    [],
  );
  const contextMenuRef = useRef<HTMLDivElement | null>(null);
  const selectionAnchorRef = useRef<string | null>(null);

  useEffect(() => {
    setSelectedAssetPaths((current) => {
      const filtered = current.filter((filePath) => assets.some((asset) => asset.filePath === filePath));
      if (filtered.length === 0) {
        selectionAnchorRef.current = null;
      } else if (
        selectionAnchorRef.current &&
        !assets.some((asset) => asset.filePath === selectionAnchorRef.current)
      ) {
        selectionAnchorRef.current = null;
      }
      return filtered;
    });
  }, [assets]);

  useEffect(() => {
    if (!contextMenu) {
      return;
    }

    const handleClose = (event: PointerEvent) => {
      if (contextMenuRef.current?.contains(event.target as Node | null)) {
        return;
      }

      setContextMenu(null);
    };
    const handleBlur = () => setContextMenu(null);
    window.addEventListener("pointerdown", handleClose);
    window.addEventListener("blur", handleBlur);

    return () => {
      window.removeEventListener("pointerdown", handleClose);
      window.removeEventListener("blur", handleBlur);
    };
  }, [contextMenu]);

  // En Android, atras cierra el menu contextual en vez de salir.
  const closeContextMenu = useCallback(() => setContextMenu(null), []);
  useDismissOnBack(closeContextMenu, contextMenu !== null);
  // Anclado al cursor, un clic derecho en los últimos audios abría el menú por
  // debajo del borde de la ventana y no se podía llegar a sus opciones.
  const contextMenuPosition = useViewportClampedMenu(
    contextMenuRef,
    contextMenu,
    contextMenu?.x ?? 0,
    contextMenu?.y ?? 0,
  );

  const selectedAssetPathSet = useMemo(() => new Set(selectedAssetPaths), [selectedAssetPaths]);
  const selectedAssets = useMemo(
    () => assets.filter((asset) => selectedAssetPathSet.has(asset.filePath)),
    [assets, selectedAssetPathSet],
  );

  const rootAssets = useMemo(
    () => assets.filter((asset) => !asset.folderPath),
    [assets],
  );
  const folderGroups = useMemo(() => {
    const assetsByFolder = new Map<string, PendingLibraryAssetSummary[]>();

    for (const folderPath of folders) {
      assetsByFolder.set(folderPath, []);
    }

    for (const asset of assets) {
      if (!asset.folderPath) {
        continue;
      }

      const groupedAssets = assetsByFolder.get(asset.folderPath) ?? [];
      groupedAssets.push(asset);
      assetsByFolder.set(asset.folderPath, groupedAssets);
    }

    return [...assetsByFolder.entries()]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([folderPath, groupedAssets]) => ({
        folderPath,
        assets: groupedAssets.sort((left, right) => left.fileName.localeCompare(right.fileName)),
      }));
  }, [assets, folders]);

  const updateAssetSelection = (asset: PendingLibraryAssetSummary, isToggleSelection: boolean) => {
    setSelectedAssetPaths((current) => {
      if (!isToggleSelection) {
        return [asset.filePath];
      }

      return current.includes(asset.filePath)
        ? current.filter((filePath) => filePath !== asset.filePath)
        : [...current, asset.filePath];
    });
    selectionAnchorRef.current = asset.filePath;
  };

  const applyRangeSelection = (
    asset: PendingLibraryAssetSummary,
    groupAssets: PendingLibraryAssetSummary[],
  ) => {
    const anchor = selectionAnchorRef.current;
    const anchorIndex = anchor
      ? groupAssets.findIndex((candidate) => candidate.filePath === anchor)
      : -1;
    const targetIndex = groupAssets.findIndex(
      (candidate) => candidate.filePath === asset.filePath,
    );

    // If anchor is missing or in a different group, treat as plain single select
    // and seed the anchor with the current click.
    if (anchorIndex < 0 || targetIndex < 0) {
      setSelectedAssetPaths([asset.filePath]);
      selectionAnchorRef.current = asset.filePath;
      return;
    }

    const [start, end] =
      anchorIndex <= targetIndex
        ? [anchorIndex, targetIndex]
        : [targetIndex, anchorIndex];
    const rangePaths = groupAssets
      .slice(start, end + 1)
      .map((candidate) => candidate.filePath);
    setSelectedAssetPaths(rangePaths);
    // Anchor stays put across range extensions.
  };

  const handleAssetSelect = (
    event: MouseEvent<HTMLDivElement>,
    asset: PendingLibraryAssetSummary,
    groupAssets: PendingLibraryAssetSummary[],
  ) => {
    // Android has no Ctrl/Shift: every tap toggles, so multi-select builds
    // up naturally (Google Files / Photos pattern) and the action bar below
    // offers the bulk actions.
    if (isMobileApp) {
      updateAssetSelection(asset, true);
      return;
    }
    if (event.shiftKey) {
      applyRangeSelection(asset, groupAssets);
      return;
    }
    updateAssetSelection(asset, event.ctrlKey || event.metaKey);
  };

  // El WebView móvil no emite `contextmenu` al mantener el dedo, así que sin
  // esto la biblioteca no tenía menú en el teléfono: ni borrar, ni renombrar
  // carpetas, ni mover audios. Ver ../timeline/useTouchContextMenu.
  const assetTouchMenu = useTouchContextMenu();
  const folderTouchMenu = useTouchContextMenu();

  const openContextMenu = (
    event: MouseEvent<HTMLElement>,
    title: string,
    actions: ContextMenuAction[],
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const { x, y } = clientToZoomedCoords(event.clientX, event.clientY);
    setContextMenu({
      x,
      y,
      title,
      actions,
    });
  };

  /** Segundo nivel del menú: elegir la carpeta destino.
   *
   * En escritorio mover un audio a una carpeta es arrastrarlo a su cabecera. En
   * un móvil ese arrastre no existe (compite con el desplazamiento del panel),
   * así que la biblioteca no tenía NINGUNA forma de meter un audio en una
   * carpeta. En vez de inventar una pantalla nueva, el mismo menú se reescribe
   * con la lista de carpetas: es el patrón "mover a…" de cualquier gestor de
   * archivos y funciona igual con ratón. */
  const openMoveToFolderMenu = (
    anchor: { x: number; y: number },
    contextAssets: PendingLibraryAssetSummary[],
  ) => {
    const filePaths = contextAssets.map((candidate) => candidate.filePath);
    // Una sola carpeta de origen ⇒ se puede deshabilitar el destino en el que
    // ya están. Con una selección repartida no hay tal cosa, y deshabilitar por
    // "alguna está aquí" escondería un movimiento legítimo del resto.
    const originFolders = new Set(
      contextAssets.map((candidate) => candidate.folderPath ?? null),
    );
    const currentFolder =
      originFolders.size === 1 ? [...originFolders][0] : undefined;

    setContextMenu({
      ...anchor,
      title: t("library.moveToFolderTitle", { count: contextAssets.length }),
      actions: [
        {
          label: t("library.rootFolder"),
          disabled: currentFolder === null,
          onSelect: () => onMoveAssetsToFolder(filePaths, null),
        },
        ...folders.map((folderPath) => ({
          label: folderPath,
          disabled: currentFolder === folderPath,
          onSelect: () => onMoveAssetsToFolder(filePaths, folderPath),
        })),
      ],
    });
  };

  const assetContextMenu = (
    asset: PendingLibraryAssetSummary,
    anchor: { x: number; y: number },
  ) => {
    if (asset.isPending) {
      return [];
    }

    const contextAssets = selectedAssetPathSet.has(asset.filePath) ? selectedAssets : [asset];

    const actions: ContextMenuAction[] = [
      {
        label: t("library.moveToFolder"),
        // Sin carpetas no hay a dónde mover; "a la raíz" ya está debajo.
        disabled: folders.length === 0,
        onSelect: () => openMoveToFolderMenu(anchor, contextAssets),
      },
      {
        label: contextAssets.length > 1
          ? t("library.deleteAssets", { count: contextAssets.length })
          : t("library.deleteAsset", { name: asset.fileName }),
        disabled: contextAssets.some((candidate) => deletingFilePath === candidate.filePath),
        onSelect: () => onDeleteRequested(contextAssets),
      },
      {
        label: asset.folderPath ? t("library.moveToRoot") : t("library.moveToRootDisabled"),
        disabled: !asset.folderPath,
        onSelect: () => onMoveAssetsToFolder(contextAssets.map((candidate) => candidate.filePath), null),
      },
    ];

    if (asset.isMissing && onLocateAsset) {
      actions.unshift({
        label: t("library.locateFile"),
        onSelect: () => onLocateAsset(asset.filePath),
      });
    }

    return actions;
  };

  const openVideoContextMenu = (event: MouseEvent<HTMLElement>, asset: VideoAssetSummary) => {
    const { placeAtPlayhead, deleteAssets } = useVideoStore.getState();
    const actions: ContextMenuAction[] = [];
    if (placeAtPlayhead && !asset.isMissing) {
      actions.push({
        label: t("transport.video.placeAtPlayhead"),
        onSelect: () => placeAtPlayhead(asset),
      });
    }
    if (deleteAssets) {
      actions.push({
        label: t("transport.video.deleteFromLibrary"),
        onSelect: () => deleteAssets([asset]),
      });
    }
    if (actions.length) openContextMenu(event, asset.fileName, actions);
  };

  const folderContextMenu = (
    folderPath: string | null,
    groupAssets: PendingLibraryAssetSummary[],
  ) => {
    const actions: ContextMenuAction[] = [];

    if (onAddFolderToTimeline) {
      const placeableAssets = groupAssets.filter(
        (candidate) => !candidate.isPending,
      );
      actions.push({
        label: t("library.addFolderToTimeline", {
          count: placeableAssets.length,
        }),
        disabled: placeableAssets.length === 0,
        onSelect: () => onAddFolderToTimeline(folderPath, placeableAssets),
      });
    }

    if (!folderPath) {
      actions.push({
        label: t("library.createFolder"),
        onSelect: onCreateFolder,
      });
      return actions;
    }

    actions.push(
      {
        label: t("library.renameFolder"),
        onSelect: () => onRenameFolder(folderPath),
      },
      {
        label: t("library.deleteFolder"),
        onSelect: () => onDeleteFolder(folderPath),
      },
    );
    return actions;
  };

  const handleAssetKeyDown = (event: KeyboardEvent<HTMLDivElement>, asset: PendingLibraryAssetSummary) => {
    if (event.key === "Delete" && selectedAssets.length > 0) {
      event.preventDefault();
      onDeleteRequested(selectedAssets);
      return;
    }

    if (event.key !== "Enter" && event.key !== " ") {
      return;
    }

    event.preventDefault();
    updateAssetSelection(asset, event.ctrlKey || event.metaKey);
  };

  const handlePanelKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Delete" || selectedAssets.length === 0) {
      return;
    }

    event.preventDefault();
    onDeleteRequested(selectedAssets);
  };

  const handleAssetPointerDown = (event: ReactPointerEvent<HTMLDivElement>, asset: PendingLibraryAssetSummary) => {
    // No pointer-drag to the timeline on Android: it fights touch scrolling,
    // and the selection action bar covers the "take these to the timeline"
    // flow instead.
    if (isMobileApp) {
      return;
    }
    if (event.button !== 0 || asset.isPending) {
      return;
    }

    const draggedAssets =
      selectedAssetPathSet.has(asset.filePath) && selectedAssetPaths.length > 1
        ? assets.filter((candidate) => selectedAssetPathSet.has(candidate.filePath))
        : [asset];
    const dragPayload = draggedAssets.map((draggedAsset) => ({
      file_path: draggedAsset.filePath,
      durationSeconds: draggedAsset.durationSeconds,
    }));
    onPointerDragStart?.({
      payload: dragPayload,
      origin: { x: event.clientX, y: event.clientY },
      current: { x: event.clientX, y: event.clientY },
    });
  };

  const handleAssetMouseDown = (event: MouseEvent<HTMLDivElement>, asset: PendingLibraryAssetSummary) => {
    if (
      typeof window !== "undefined" &&
      typeof (window as Window & { PointerEvent?: unknown }).PointerEvent === "function"
    ) {
      return;
    }

    if (event.button !== 0 || asset.isPending) {
      return;
    }

    const draggedAssets =
      selectedAssetPathSet.has(asset.filePath) && selectedAssetPaths.length > 1
        ? assets.filter((candidate) => selectedAssetPathSet.has(candidate.filePath))
        : [asset];
    const dragPayload = draggedAssets.map((draggedAsset) => ({
      file_path: draggedAsset.filePath,
      durationSeconds: draggedAsset.durationSeconds,
    }));

    onPointerDragStart?.({
      payload: dragPayload,
      origin: { x: event.clientX, y: event.clientY },
      current: { x: event.clientX, y: event.clientY },
    });
  };

  // Drag a whole folder onto the timeline to lay down every audio it holds as
  // one song named after the folder. The header is a <summary>, which toggles
  // the <details> on click, so we must not hand the drag over on mousedown:
  // we arm here and only start once the pointer has actually travelled
  // DRAG_THRESHOLD_PX, leaving a plain click free to collapse/expand.
  // Pending assets are excluded (they have no importable path yet); missing
  // ones are kept, matching how they behave when dragged individually.
  const startFolderDrag = (
    event: ReactPointerEvent<HTMLElement> | MouseEvent<HTMLElement>,
    folderPath: string | null,
    groupAssets: PendingLibraryAssetSummary[],
  ) => {
    if (event.button !== 0) {
      return;
    }
    // Igual que con los audios sueltos: en móvil el arrastre al timeline pelea
    // con el desplazamiento del panel, y en vertical la biblioteca tapa el
    // timeline entero, asi que no hay dónde soltar. Ahí el trabajo lo hace
    // "Añadir al timeline" del menú (ver folderContextMenu).
    if (isMobileApp) {
      return;
    }

    const folderName = folderPath ?? t("library.rootFolder");
    const payload = groupAssets
      .filter((asset) => !asset.isPending)
      .map((asset) => ({
        file_path: asset.filePath,
        durationSeconds: asset.durationSeconds,
      }));

    const origin = { x: event.clientX, y: event.clientY };
    let armed = true;

    const disarm = () => {
      armed = false;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", disarm);
      window.removeEventListener("pointercancel", disarm);
    };

    function onMove(moveEvent: PointerEvent) {
      if (!armed) {
        return;
      }
      if (
        Math.hypot(moveEvent.clientX - origin.x, moveEvent.clientY - origin.y) <
        DRAG_THRESHOLD_PX
      ) {
        return;
      }
      disarm();
      onPointerDragStart?.({
        payload,
        origin,
        current: { x: moveEvent.clientX, y: moveEvent.clientY },
        folderName,
      });
    }

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", disarm);
    window.addEventListener("pointercancel", disarm);
  };

  const renderAssetRows = (groupAssets: PendingLibraryAssetSummary[]) => {
    return groupAssets.length ? (
      <div className="lt-library-asset-list" role="list" aria-label={t("library.assetListAria")}>
        {groupAssets.map((asset) => {
          const isSelected = selectedAssetPathSet.has(asset.filePath);
          const isPending = Boolean(asset.isPending);

          return (
            <div key={asset.filePath} role="listitem" className={`lt-library-asset-row ${isSelected ? "is-selected" : ""}`}>
              <div
                className={`lt-library-asset ${asset.isMissing ? "is-missing" : ""} ${isPending ? "is-pending" : ""}`}
                role="button"
                tabIndex={0}
                aria-label={asset.fileName}
                aria-pressed={isSelected}
                title={asset.fileName}
                onClick={(event) => {
                  // Tras una pulsación larga el WebView emite además un click:
                  // sin tragárselo, abrir el menú también cambiaba la selección.
                  if (assetTouchMenu.consumeTriggered()) {
                    return;
                  }
                  handleAssetSelect(event, asset, groupAssets);
                }}
                onMouseDown={(event) => handleAssetMouseDown(event, asset)}
                onPointerDown={(event) => {
                  if (!isPending) {
                    assetTouchMenu.begin(event);
                  }
                  handleAssetPointerDown(event, asset);
                }}
                onPointerMove={assetTouchMenu.move}
                onPointerUp={assetTouchMenu.cancel}
                onPointerCancel={assetTouchMenu.cancel}
                onContextMenu={(event) => {
                  if (isPending) {
                    event.preventDefault();
                    return;
                  }

                  if (!selectedAssetPathSet.has(asset.filePath)) {
                    updateAssetSelection(asset, event.ctrlKey || event.metaKey);
                  }
                  const anchor = clientToZoomedCoords(
                    event.clientX,
                    event.clientY,
                  );
                  openContextMenu(
                    event,
                    asset.fileName,
                    assetContextMenu(asset, anchor),
                  );
                }}
                onKeyDown={(event) => handleAssetKeyDown(event, asset)}
              >
                <span className="lt-library-asset-icon material-symbols-outlined">
                  {isPending ? "hourglass_top" : asset.isMissing ? "warning" : "music_note"}
                </span>
                {/* Duration leads the row instead of trailing it: it is four
                    characters of tabular digits, while the name is the part
                    that actually tells assets apart and was being clipped to
                    "bass-1.w..." to keep a fixed right-hand column that only
                    matters WHILE importing. */}
                {isPending ? null : (
                  <span className="lt-library-asset-duration">
                    {formatAssetDuration(asset.durationSeconds)}
                  </span>
                )}
                <span className="lt-library-asset-copy" title={asset.fileName}>{asset.fileName}</span>
                {isPending ? (
                  <span
                    className="lt-library-asset-status"
                    // A failed import carries the backend's reason (e.g. "no
                    // cabe aqui: solo hay 0:12 libres antes de 'Song 5'").
                    // Surface it on hover — the status label alone only says
                    // "Error al importar", which reads as if the file were
                    // corrupt.
                    title={
                      asset.pendingError
                        ? formatUserFacingError(asset.pendingError, t)
                        : undefined
                    }
                  >
                    {getPendingClipLabel(asset.pendingStatus ?? "queued", t)}
                  </span>
                ) : null}
              </div>
            </div>
          );
        })}
      </div>
    ) : (
      <p className="lt-library-folder-empty">{t("library.emptyFolder")}</p>
    );
  };

  return (
    <aside className="lt-library-panel" data-lt-tour={TOUR_TARGETS.libraryPanel} aria-label={t("library.panelAria")}>
      <div className="lt-library-panel-header">
        <div>
          <span className="lt-library-panel-eyebrow">{t("library.eyebrow")}</span>
          <h2>{t("library.title")}</h2>
        </div>

        <div className="lt-library-panel-actions">
          <button
            type="button"
            className="lt-library-folder-button"
            data-lt-tour={TOUR_TARGETS.libraryNewFolder}
            onClick={onCreateFolder}
            disabled={!canImport || isImporting}
          >
            <span className="material-symbols-outlined">create_new_folder</span>
            {t("library.folderButton")}
          </button>
          <button
            type="button"
            className="lt-library-import-button"
            data-lt-tour={TOUR_TARGETS.libraryImport}
            onClick={onImport}
            disabled={!canImport || isImporting}
          >
            <span className="material-symbols-outlined">audio_file</span>
            {isImporting ? t("library.importing") : t("library.importAudio")}
          </button>
        </div>
      </div>

      <div className="lt-library-panel-meta" aria-live="polite">
        <span>{t("library.assetsCount", { count: assets.length })}</span>
        <span>{t("library.foldersCount", { count: folders.length })}</span>
        <span>
          {selectedAssetPaths.length > 1
            ? t("library.selectedCount", { count: selectedAssetPaths.length })
            : canImport
              ? t("library.deleteHint")
              : t("library.openSessionHint")}
        </span>
      </div>

      {isImporting && importProgress ? (
        <div className="lt-library-progress" aria-live="polite">
          <div className="lt-library-progress-copy is-spinner-only">
            <span className="lt-library-progress-spinner" aria-hidden="true" />
            <strong>{importProgress.message}</strong>
          </div>
        </div>
      ) : null}

      <div className="lt-library-panel-body" onKeyDown={handlePanelKeyDown} tabIndex={0}>
        {isLoading ? <p className="lt-library-panel-empty">{t("library.loading")}</p> : null}

        {!isLoading && !assets.length && !folders.length ? (
          <p className="lt-library-panel-empty">
            {t("library.empty")}
          </p>
        ) : null}

        {!isLoading && (assets.length || folders.length) ? (
          <div className="lt-library-asset-groups">
            <details
              className="lt-library-root-group"
              open={!collapsedFolderPaths.has("")}
              onToggle={(event) =>
                setFolderCollapsed(
                  "",
                  !(event.currentTarget as HTMLDetailsElement).open,
                )
              }
            >
              <summary
                className={`lt-library-folder-summary ${dragTargetFolderPath === null ? "is-drag-target" : ""}`}
                data-library-folder-drop-target="true"
                data-library-folder-path=""
                onPointerDown={(event) => {
                  folderTouchMenu.begin(event);
                  startFolderDrag(event, null, rootAssets);
                }}
                onPointerMove={folderTouchMenu.move}
                onPointerUp={folderTouchMenu.cancel}
                onPointerCancel={folderTouchMenu.cancel}
                onClick={(event) => {
                  // El <summary> pliega el grupo al hacer click; tras abrir el
                  // menú con el dedo eso plegaría la carpeta a la vez.
                  if (folderTouchMenu.consumeTriggered()) {
                    event.preventDefault();
                  }
                }}
                onContextMenu={(event) =>
                  openContextMenu(
                    event,
                    t("library.rootFolder"),
                    folderContextMenu(null, rootAssets),
                  )
                }
              >
                <span className="material-symbols-outlined">home_storage</span>
                <span className="lt-library-folder-copy">
                  <strong title={t("library.rootFolder")}>{t("library.rootFolder")}</strong>
                  <small>{t("library.assetsInFolder", { count: rootAssets.length })}</small>
                </span>
                {onOrganizeBySong && rootAssets.length > 0 ? (
                  <button
                    type="button"
                    className="lt-library-organize-button"
                    aria-label={t("library.organize.button")}
                    title={t("library.organize.hint")}
                    // Inside the <summary>: without these the press would
                    // start dragging the group and the click would fold it.
                    onPointerDown={(event) => event.stopPropagation()}
                    onClick={(event) => {
                      event.preventDefault();
                      event.stopPropagation();
                      onOrganizeBySong();
                    }}
                  >
                    <span className="material-symbols-outlined">auto_fix_high</span>
                  </button>
                ) : null}
              </summary>
              <div className="lt-library-group-list">{renderAssetRows(rootAssets)}</div>
            </details>

            {folderGroups.map((group) => (
              <details
                key={group.folderPath}
                className="lt-library-folder-group"
                open={!collapsedFolderPaths.has(group.folderPath)}
                onToggle={(event) =>
                  setFolderCollapsed(
                    group.folderPath,
                    !(event.currentTarget as HTMLDetailsElement).open,
                  )
                }
              >
                <summary
                  className={`lt-library-folder-summary ${dragTargetFolderPath === group.folderPath ? "is-drag-target" : ""}`}
                  data-library-folder-drop-target="true"
                  data-library-folder-path={group.folderPath}
                  onPointerDown={(event) => {
                    folderTouchMenu.begin(event);
                    startFolderDrag(event, group.folderPath, group.assets);
                  }}
                  onPointerMove={folderTouchMenu.move}
                  onPointerUp={folderTouchMenu.cancel}
                  onPointerCancel={folderTouchMenu.cancel}
                  onClick={(event) => {
                    if (folderTouchMenu.consumeTriggered()) {
                      event.preventDefault();
                    }
                  }}
                  onContextMenu={(event) =>
                    openContextMenu(
                      event,
                      group.folderPath,
                      folderContextMenu(group.folderPath, group.assets),
                    )
                  }
                >
                  <span className="material-symbols-outlined">folder</span>
                  <span className="lt-library-folder-copy">
                    <strong title={group.folderPath}>{group.folderPath}</strong>
                    <small>{t("library.assetsInFolder", { count: group.assets.length })}</small>
                  </span>
                </summary>
                <div className="lt-library-group-list">{renderAssetRows(group.assets)}</div>
              </details>
            ))}
          </div>
        ) : null}

        {isMobileApp ? null : (
          <VideoLibrarySection onAssetContextMenu={openVideoContextMenu} />
        )}

        {contextMenu ? (
          <>
          <div
            // En móvil el menú NO se ancla al dedo: anclado, cualquier pulsación
            // en la mitad inferior del panel -y la barra de selección está
            // justo ahí- lo abría fuera de la pantalla. Como hoja inferior
            // siempre cae dentro, y los destinos crecen a tamaño de dedo.
            className={`lt-context-menu${isMobileApp ? " is-mobile-sheet" : ""}`}
            ref={contextMenuRef}
            style={
              isMobileApp
                ? undefined
                : {
                    left: contextMenuPosition.left,
                    top: contextMenuPosition.top,
                    maxHeight: contextMenuPosition.maxHeight,
                  }
            }
            onClick={(event) => event.stopPropagation()}
          >
            <strong>{contextMenu.title}</strong>
            {contextMenu.actions.map((action) => (
              <button
                key={action.label}
                type="button"
                disabled={action.disabled}
                onClick={() => {
                  setContextMenu(null);
                  action.onSelect();
                }}
              >
                {action.label}
              </button>
            ))}
          </div>
          <ScrollHint />
          </>
        ) : null}
      </div>

      {isMobileApp && selectedAssets.length > 0 && onAddSelectionToTimeline ? (
        <div className="lt-library-mobile-actionbar">
          {/* Dos filas: en apaisado el panel mide ~15rem y la cuenta, dos
              botones con texto y la X no caben en una sola — el botón principal
              se partía en tres líneas y la X se salía del panel. */}
          <div className="lt-library-mobile-actionbar-head">
            <span className="lt-library-mobile-actionbar-count">
              {t("library.selectedCount", { count: selectedAssets.length })}
            </span>
            <button
              type="button"
              className="lt-library-mobile-actionbar-clear"
              aria-label={t("library.clearSelection")}
              onClick={() => setSelectedAssetPaths([])}
            >
              <span className="material-symbols-outlined">close</span>
            </button>
          </div>
          <div className="lt-library-mobile-actionbar-actions">
          <button
            type="button"
            className="lt-library-mobile-actionbar-add"
            onClick={() => {
              const assetsToAdd = selectedAssets.filter(
                (asset) => !asset.isPending && !asset.isMissing,
              );
              setSelectedAssetPaths([]);
              if (assetsToAdd.length > 0) {
                onAddSelectionToTimeline(assetsToAdd);
              }
            }}
          >
            <span className="material-symbols-outlined">playlist_add</span>
            {t("library.addToTimeline", { count: selectedAssets.length })}
          </button>
          {/* Organizar la selección: el equivalente táctil de arrastrar los
              audios a la cabecera de una carpeta. La barra ya es el sitio de
              las acciones en lote, así que no hace falta buscar el menú de
              ninguna fila en concreto. */}
          <button
            type="button"
            className="lt-library-mobile-actionbar-move"
            disabled={folders.length === 0}
            onClick={(event) => {
              const bounds = event.currentTarget.getBoundingClientRect();
              openMoveToFolderMenu(
                clientToZoomedCoords(bounds.left, bounds.top),
                selectedAssets,
              );
              event.currentTarget.blur();
            }}
          >
            <span className="material-symbols-outlined">drive_file_move</span>
            {t("library.moveToFolderShort")}
          </button>
          </div>
        </div>
      ) : null}
    </aside>
  );
}
