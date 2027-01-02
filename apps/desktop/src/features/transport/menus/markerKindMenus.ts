import { confirmDialog } from "../../../shared/dialog/dialogService";
import type { MarkerCategory, MarkerKind, SectionMarkerSummary, TransportSnapshot } from "../desktopApi";
import { createSectionMarker, setSectionMarkerKind, updateSectionMarker } from "../desktopApi";
import {
  availableCueKinds,
  availableSectionKinds,
  markerCategory,
  markerKindCategory,
  markerKindColor,
  markerKindLabel,
  markerKindNeedsVariant,
  markerKindVariants,
} from "../markerKinds";
import { formatClock } from "../helpers";
import { laneFor, sectionMarkerAt } from "./sectionCollision";
import { useCustomCuesStore } from "../voiceGuide/customCuesStore";
import { pickCustomCue } from "../voiceGuide/customCueWindowStore";
import type { CustomVoiceCue } from "@libretracks/shared/models";
import type { ContextMenuAction } from "../types";
import type { TimelineMenuDeps } from "./timelineMenus";

/**
 * Todo lo que tiene que ver con el TIPO de una marca: crear una ya tipificada
 * y cambiarle el tipo a una que ya existe.
 *
 * Sale de `timelineMenus.ts` por tamano —el fichero tocaba su presupuesto— y
 * porque es un bloque con frontera limpia: solo necesita las dependencias
 * comunes y el desplazador de la posicion del menu. Mismo patron que
 * `midiMenus.ts`.
 *
 * El vocabulario es largo a proposito: 22 tipos de seccion, 13 de aviso y
 * variantes numeradas. Es lo que da sentido a la vista DAW, que se nutre de
 * las marcas.
 */
export function createMarkerKindMenus(
  getDeps: () => TimelineMenuDeps,
  bumpContextMenuPosition: () => { x: number; y: number },
) {
  /** Un anuncio personalizado en una marca que ya existe: el tipo, el WAV que
   * dice, su nombre y la fila. En la de secciones se anuncia con su cuenta,
   * como un verso; en la de avisos, suelto. */
  function applyCustomCue(
    section: SectionMarkerSummary,
    lane: MarkerCategory,
    customCue: CustomVoiceCue,
  ) {
    const d = getDeps();
    void d.runAction(async () => {
      const freeLane = await laneWithRoom(lane, section.startSeconds, section.id);
      if (!freeLane) return;
      await setSectionMarkerKind(section.id, "custom_cue", null, customCue.name);
      const nextSnapshot = await updateSectionMarker(
        section.id,
        customCue.label,
        section.startSeconds,
        freeLane,
      );
      d.applyPlaybackSnapshot(nextSnapshot);
      d.setStatus(
        d.t("transport.status.markerKindSet", { name: section.name, kind: customCue.label }),
      );
    });
  }

  /** Two sections cannot share a spot: offers the cue lane instead. `null` =
   * the user would rather leave things as they were. */
  async function laneWithRoom(lane: MarkerCategory, seconds: number, exceptId?: string) {
    const d = getDeps();
    if (lane === "cue" || !sectionMarkerAt(d.songRef.current, seconds, exceptId)) return lane;
    return (await confirmDialog(d.t("transport.markerCollision.askCue"))) ? "cue" : null;
  }

  function applyMarkerKind(
    section: SectionMarkerSummary,
    kind: MarkerKind,
    variant: number | null,
  ) {
    const d = getDeps();
    const { t } = d;
    void d.runAction(async () => {
      // Turning it into a section where another section already sits: two
      // sections cannot share a spot, so offer the cue lane.
      const asCue =
        laneFor(kind, section.categoryOverride) === "section" &&
        sectionMarkerAt(d.songRef.current, section.startSeconds, section.id) !== null;
      if (asCue && !(await confirmDialog(t("transport.markerCollision.askCue")))) return;
      let nextSnapshot = await setSectionMarkerKind(section.id, kind, variant);
      if (asCue) {
        nextSnapshot = await updateSectionMarker(
          section.id,
          section.name,
          section.startSeconds,
          "cue",
        );
      }
      d.applyPlaybackSnapshot(nextSnapshot);
      const kindLabel = markerKindLabel(kind, t);
      d.setStatus(
        t("transport.status.markerKindSet", {
          name: section.name,
          kind: variant ? `${kindLabel} ${variant}` : kindLabel,
        }),
      );
    });
  }

  function createCustomCueMarker(
    positionSeconds: number,
    lane: MarkerCategory,
    customCue: CustomVoiceCue,
  ) {
    void getDeps().runAction(async () => {
      const freeLane = await laneWithRoom(lane, positionSeconds);
      if (!freeLane) return;
      showCreatedMarker(
        await createSectionMarker(positionSeconds, {
          kind: "custom_cue",
          name: customCue.label,
          cueName: customCue.name,
          categoryOverride: freeLane,
        }),
        positionSeconds,
      );
    });
  }

  function showCreatedMarker(snapshot: TransportSnapshot, positionSeconds: number) {
    const d = getDeps();
    d.applyPlaybackSnapshot(snapshot);
    d.clearSelection();
    d.setSelectedRegionId(null);
    d.setSelectedTimelineRange(null);
    d.setStatus(d.t("transport.status.markerCreatedAt", { time: formatClock(positionSeconds) }));
  }

  // Create a new marker already typed and named after its kind. A null kind
  // creates an untyped (Custom) marker with the backend's generic name.
  function createTypedMarker(
    positionSeconds: number,
    kind: MarkerKind | null,
    variant: number | null,
  ) {
    const d = getDeps();
    const { t } = d;
    void d.runAction(async () => {
      // A section where another section already sits: two sections cannot
      // share a spot. Offer the cue lane; "no" creates nothing.
      const asCue =
        laneFor(kind) === "section" && sectionMarkerAt(d.songRef.current, positionSeconds) !== null;
      if (asCue && !(await confirmDialog(t("transport.markerCollision.askCue")))) return;
      const name =
        kind && kind !== "custom"
          ? variant
            ? `${markerKindLabel(kind, t)} ${variant}`
            : markerKindLabel(kind, t)
          : undefined;
      const nextSnapshot = await createSectionMarker(positionSeconds, {
        kind: kind ?? undefined,
        variant,
        name,
        categoryOverride: asCue ? "cue" : null,
      });
      showCreatedMarker(nextSnapshot, positionSeconds);
    });
  }

  /** La entrada que abre la ventana de anuncios: con búsqueda, porque un menú
   * con decenas de audios no se puede usar. */
  function customCueEntry(
    onPick: (cue: CustomVoiceCue) => void,
    current: { name: string | null } | null = null,
  ): ContextMenuAction {
    // Mientras se abre el menú, la lista se pone al día en segundo plano.
    void useCustomCuesStore.getState().refresh();
    const count = useCustomCuesStore.getState().cues.length;
    return {
      label: `${getDeps().t("transport.customCues.group")}${count ? ` (${count})` : ""}…${
        current ? " ✓" : ""
      }`,
      swatch: markerKindColor("custom_cue"),
      onSelect: () => pickCustomCue(onPick, current?.name ?? null),
    };
  }

  // Variant chooser used when creating a numbered section (Verse 1-6, ...).
  function openCreateMarkerVariantMenu(
    positionSeconds: number,
    kind: MarkerKind,
  ) {
    const d = getDeps();
    const variants = markerKindVariants(kind);
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title: markerKindLabel(kind, d.t),
      actions: [
        ...(markerKindNeedsVariant(kind)
          ? []
          : [
              {
                label: markerKindLabel(kind, d.t),
                swatch: markerKindColor(kind),
                onSelect: () => createTypedMarker(positionSeconds, kind, null),
              },
            ]),
        ...variants.map((n) => ({
          label: `${markerKindLabel(kind, d.t)} ${n}`,
          swatch: markerKindColor(kind),
          onSelect: () => createTypedMarker(positionSeconds, kind, n),
        })),
      ],
    });
  }

  // Submenu listing section or cue kinds to create a new marker of that type.
  function openCreateMarkerKindList(
    positionSeconds: number,
    kinds: readonly MarkerKind[],
    title: string,
    lane: MarkerCategory,
  ) {
    const d = getDeps();
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title,
      actions: [...kinds.map((kind) => {
        const hasVariants = markerKindVariants(kind).length > 0;
        return {
          label: `${markerKindLabel(kind, d.t)}${hasVariants ? " ▸" : ""}`,
          swatch: markerKindColor(kind),
          onSelect: () =>
            hasVariants
              ? openCreateMarkerVariantMenu(positionSeconds, kind)
              : createTypedMarker(positionSeconds, kind, null),
        };
      }), customCueEntry((cue) => createCustomCueMarker(positionSeconds, lane, cue))],
    });
  }

  // Top-level chooser shown when creating a marker: Section / Cue / Custom.
  function openCreateMarkerKindMenu(positionSeconds: number) {
    const d = getDeps();
    const { t } = d;
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title: t("transport.menu.createMarker"),
      actions: [
        {
          label: `${t("transport.menu.markerKindSectionsGroup")} ▸`,
          onSelect: () =>
            openCreateMarkerKindList(
              positionSeconds,
              availableSectionKinds().filter((kind) => kind !== "custom"),
              t("transport.menu.markerKindSectionsGroup"),
              "section",
            ),
        },
        {
          label: `${t("transport.menu.markerKindCuesGroup")} ▸`,
          onSelect: () =>
            openCreateMarkerKindList(
              positionSeconds,
              availableCueKinds(d.appSettings.voiceGuideLanguage),
              t("transport.menu.markerKindCuesGroup"),
              "cue",
            ),
        },
        customCueEntry((cue) => createCustomCueMarker(positionSeconds, "cue", cue)),
        {
          label: markerKindLabel("custom", t),
          swatch: markerKindColor("custom"),
          onSelect: () => createTypedMarker(positionSeconds, null, null),
        },
      ],
    });
  }

  // Entradas directas a cada lista de tipos, sin pasar por el selector de
  // grupo. La barra tactil ya distingue "+ Seccion" de "+ Aviso", asi que
  // preguntar otra vez a cual de los dos grupos pertenece sobra.
  function openCreateSectionKindMenu(positionSeconds: number) {
    const d = getDeps();
    openCreateMarkerKindList(
      positionSeconds,
      availableSectionKinds().filter((kind) => kind !== "custom"),
      d.t("transport.menu.markerKindSectionsGroup"),
      "section",
    );
  }

  function openCreateCueKindMenu(positionSeconds: number) {
    const d = getDeps();
    openCreateMarkerKindList(
      positionSeconds,
      availableCueKinds(d.appSettings.voiceGuideLanguage),
      d.t("transport.menu.markerKindCuesGroup"),
      "cue",
    );
  }

  // Variant chooser for kinds that ship numbered recordings (Verse 1-6, ...).
  function openMarkerVariantMenu(
    section: SectionMarkerSummary,
    kind: MarkerKind,
  ) {
    const d = getDeps();
    const variants = markerKindVariants(kind);
    const current = section.kind === kind ? (section.variant ?? null) : null;
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title: markerKindLabel(kind, d.t),
      actions: [
        ...(markerKindNeedsVariant(kind)
          ? []
          : [
              {
                label: `${markerKindLabel(kind, d.t)}${current == null ? " ✓" : ""}`,
                swatch: markerKindColor(kind),
                onSelect: () => applyMarkerKind(section, kind, null),
              },
            ]),
        ...variants.map((n) => ({
          label: `${markerKindLabel(kind, d.t)} ${n}${current === n ? " ✓" : ""}`,
          swatch: markerKindColor(kind),
          onSelect: () => applyMarkerKind(section, kind, n),
        })),
      ],
    });
  }

  // Submenu listing a set of kinds (sections or cues). Sections may open a
  // further variant submenu; cues apply directly (no numbered variants).
  function openMarkerKindList(
    section: SectionMarkerSummary,
    kinds: readonly MarkerKind[],
    title: string,
    lane: MarkerCategory,
  ) {
    const d = getDeps();
    const currentKind = section.kind ?? "custom";
    const next = bumpContextMenuPosition();
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title,
      actions: [...kinds.map((kind) => {
        const hasVariants = markerKindVariants(kind).length > 0;
        return {
          label: `${markerKindLabel(kind, d.t)}${hasVariants ? " ▸" : ""}${
            kind === currentKind ? " ✓" : ""
          }`,
          swatch: markerKindColor(kind),
          onSelect: () =>
            hasVariants
              ? openMarkerVariantMenu(section, kind)
              : applyMarkerKind(section, kind, null),
        };
      }), customCueEntry(
        (cue) => applyCustomCue(section, lane, cue),
        currentKind === "custom_cue" && markerCategory(section) === lane
          ? { name: section.cueName ?? null }
          : null,
      )],
    });
  }

  function openMarkerKindMenu(section: SectionMarkerSummary) {
    const d = getDeps();
    const { t } = d;
    const currentKind = section.kind ?? "custom";
    // An announcement lives in either list: its lane says which.
    const currentIsCue =
      (currentKind === "custom_cue" ? markerCategory(section) : markerKindCategory(currentKind)) ===
      "cue";
    const next = bumpContextMenuPosition();
    // Top level splits the long vocabulary into Sections vs Cues (Playback-style
    // "dynamic cues"), each opening its own list. A ✓ marks which group the
    // marker currently belongs to.
    d.setContextMenu({
      x: next.x,
      y: next.y,
      title: t("transport.menu.markerKind"),
      actions: [
        {
          label: `${t("transport.menu.markerKindSectionsGroup")} ▸${
            currentIsCue ? "" : " ✓"
          }`,
          onSelect: () =>
            openMarkerKindList(
              section,
              availableSectionKinds(),
              t("transport.menu.markerKindSectionsGroup"),
              "section",
            ),
        },
        {
          label: `${t("transport.menu.markerKindCuesGroup")} ▸${currentIsCue ? " ✓" : ""}`,
          onSelect: () =>
            openMarkerKindList(
              section,
              availableCueKinds(d.appSettings.voiceGuideLanguage),
              t("transport.menu.markerKindCuesGroup"),
              "cue",
            ),
        },
      ],
    });
  }

  return {
    createTypedMarker,
    openCreateMarkerKindMenu,
    openCreateSectionKindMenu,
    openCreateCueKindMenu,
    openMarkerKindMenu,
  };
}
