import { communityDeviceToken } from "../../../telemetry/telemetry";
import {
  communityGet,
  communityInstall,
  communityList,
  communityReport,
  communityUpload,
  communityUploads,
  type CommunityPackInfo,
  type CommunityUploadMeta,
} from "../../desktopApi";
import { useCommunityStore } from "./communityStore";
import { recordFlowFailure } from "../../../telemetry/operationTelemetry";

/**
 * Acciones de la biblioteca comunitaria de cues (plan reference-mode, paso 06).
 * El HTTP lo hace Rust; aquí solo se orquesta y se guarda el resultado en el store.
 * Los errores llegan como `community:<codigo>:<mensaje>`.
 */
export type CommunityError = { code: string; message: string };

export function parseCommunityError(error: unknown): CommunityError {
  const text = String(error instanceof Error ? error.message : error);
  const match = /community:([a-z_]+):([\s\S]*)$/.exec(text);
  return match ? { code: match[1], message: match[2] } : { code: "internal", message: text };
}

export type CommunityHandlerDeps = {
  /** Recarga la biblioteca local tras instalar. */
  reloadLibrary: () => Promise<void> | void;
  setStatus: (message: string) => void;
  translate: (key: string, options?: Record<string, unknown>) => string;
  token?: () => Promise<string>;
};

export function createCommunityHandlers(deps: CommunityHandlerDeps) {
  const store = () => useCommunityStore.getState();
  const token = deps.token ?? communityDeviceToken;
  const fail = (error: unknown) => {
    const parsed = parseCommunityError(error);
    store().set({ error: parsed, loading: false });
    return parsed;
  };

  async function search(page = 0) {
    const { query, tag, packs } = store();
    store().set({ loading: true, error: null });
    try {
      const result = await communityList(query.trim(), tag.trim().toLowerCase(), page);
      store().set({
        packs: page === 0 ? result.packs : [...packs, ...result.packs],
        hasMore: result.hasMore,
        page,
        loading: false,
      });
    } catch (error) {
      void recordFlowFailure("cue_community", error);
      fail(error);
    }
  }

  async function openDetail(info: CommunityPackInfo) {
    store().set({ detail: { info, data: null, loading: true }, error: null });
    try {
      const data = await communityGet(info.id);
      store().set({ detail: { info, data, loading: false } });
    } catch (error) {
      void recordFlowFailure("cue_community", error);
      store().set({ detail: { info, data: null, loading: false } });
      fail(error);
    }
  }

  async function install(info: CommunityPackInfo) {
    try {
      await communityInstall(info.id);
      await deps.reloadLibrary();
      deps.setStatus(deps.translate("community.installed", { name: info.name }));
      return true;
    } catch (error) {
      void recordFlowFailure("cue_community", error);
      fail(error);
      return false;
    }
  }

  async function report(info: CommunityPackInfo) {
    try {
      await communityReport(info.id, await token());
      store().set({ reported: [...store().reported, info.id] });
      deps.setStatus(deps.translate("community.reportedMessage"));
    } catch (error) {
      void recordFlowFailure("cue_community", error);
      fail(error);
    }
  }

  async function share(packId: string, meta: CommunityUploadMeta) {
    try {
      const upload = await communityUpload(packId, meta, await token());
      store().set({ uploads: [upload, ...store().uploads.filter((u) => u.remoteId !== upload.remoteId)] });
      deps.setStatus(deps.translate("community.uploaded", { name: upload.name }));
      return upload;
    } catch (error) {
      void recordFlowFailure("cue_community", error);
      fail(error);
      return null;
    }
  }

  async function loadUploads() {
    try {
      store().set({ uploads: await communityUploads() });
    } catch {
      /* "mis packs" es secundario: sin red se queda vacío */
    }
  }

  return { search, openDetail, install, report, share, loadUploads };
}

export type CommunityHandlers = ReturnType<typeof createCommunityHandlers>;
