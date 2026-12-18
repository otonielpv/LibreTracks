import { buttonMessage, refreshToken, sendMessage, sendPublicReply, textMessage } from "./graph";
import { matchesKeywords } from "./match";
import { verifySignature, timingSafeEqual } from "./signature";
import { DEFAULTS, DM_BLOCKED_REPLY } from "./texts";
import { DEFAULT_RULE_ID, type Env, type Rule, type Store } from "./types";

export const TOKEN_KEY = "ig_access_token";

export interface Deps {
  env: Env;
  store: Store;
  fetchFn: typeof fetch;
  now: () => number;
  /** En producción, ctx.waitUntil; en tests, recoge las promesas. */
  waitUntil: (p: Promise<unknown>) => void;
}

interface CommentValue {
  id?: string;
  comment_id?: string;
  text?: string;
  from?: { id?: string };
  media?: { id?: string };
}

export function verifyChallenge(url: URL, env: Env): Response {
  const ok = url.searchParams.get("hub.mode") === "subscribe" && !!env.IG_VERIFY_TOKEN && timingSafeEqual(url.searchParams.get("hub.verify_token") ?? "", env.IG_VERIFY_TOKEN);
  return ok ? new Response(url.searchParams.get("hub.challenge") ?? "", { status: 200 }) : new Response("Forbidden", { status: 403 });
}

export async function currentToken(d: Deps): Promise<string> {
  return (await d.store.getKv(TOKEN_KEY)) ?? d.env.IG_ACCESS_TOKEN;
}

export interface EffectiveRule {
  enabled: boolean;
  keywords: string | null;
  mode: "button" | "direct";
  dmText: string;
  introText: string;
  buttonText: string;
  linkText: string;
  linkButtonText: string;
  linkUrl: string;
  publicReplies: readonly string[];
}

/** Regla del reel > regla por defecto ('*') > textos integrados, campo a campo. */
export function effectiveRule(own: Rule | null, def: Rule | null): EffectiveRule {
  return {
    enabled: own ? own.enabled : def ? def.enabled : true,
    keywords: own?.keywords ?? def?.keywords ?? null,
    mode: own?.mode ?? def?.mode ?? DEFAULTS.mode,
    dmText: own?.dm_text ?? def?.dm_text ?? DEFAULTS.dm_text,
    introText: own?.intro_text ?? def?.intro_text ?? DEFAULTS.intro_text,
    buttonText: own?.button_text ?? def?.button_text ?? DEFAULTS.button_text,
    linkText: own?.link_text ?? def?.link_text ?? DEFAULTS.link_text,
    linkButtonText: own?.link_button_text ?? def?.link_button_text ?? DEFAULTS.link_button_text,
    linkUrl: own?.link_url ?? def?.link_url ?? DEFAULTS.link_url,
    publicReplies: own?.public_replies ?? def?.public_replies ?? DEFAULTS.public_replies,
  };
}

const POSTBACK_PREFIX = "get_link:";

/** Mensaje con el enlace como texto, por si Meta rechaza la plantilla con botón. */
function plainLinkText(rule: EffectiveRule): string {
  return `${rule.linkText}\n\n👉 ${rule.linkUrl}`;
}

async function loadRule(d: Deps, mediaId: string): Promise<EffectiveRule> {
  return effectiveRule(await d.store.getRule(mediaId), await d.store.getRule(DEFAULT_RULE_ID));
}

/**
 * ¿El fallo es que Instagram rechaza ESTE destinatario (y no un problema nuestro)?
 * Token caducado/permisos (190, 10, 200-299), límites (4, 17, 32, 613), red y 5xx no cuentan:
 * ahí una respuesta pública solo llenaría de ruido los comentarios.
 */
export function isDeliveryRefusal(error: string): boolean {
  if (error.startsWith("network:") || /^HTTP 5\d\d/.test(error)) return false;
  const code = Number(error.split(":")[0]);
  if ([190, 102, 10, 4, 17, 32, 341, 368, 613].includes(code) || (code >= 200 && code < 300)) return false;
  return true;
}

/** Atiende un comentario: reserva, primer mensaje, respuesta pública y registro. */
export async function processComment(d: Deps, ownId: string, entryId: string, v: CommentValue, force = false): Promise<void> {
  const commentId = v.id ?? v.comment_id;
  if (!commentId || !v.text) return;
  if (v.from?.id && (v.from.id === ownId || v.from.id === entryId)) return;
  const mediaId = v.media?.id ?? "unknown";
  const rule = await loadRule(d, mediaId);
  if (!force && (!rule.enabled || !matchesKeywords(v.text, rule.keywords))) return;
  const now = d.now();
  if (!(await d.store.claimComment(commentId, now))) return;

  const token = await currentToken(d);
  const to = { comment_id: commentId };
  let dm;
  let note: string | undefined;
  if (rule.mode === "button") {
    dm = await sendMessage(d.env, d.fetchFn, token, to, buttonMessage(rule.introText, { type: "postback", title: rule.buttonText, payload: POSTBACK_PREFIX + mediaId }));
    if (!dm.ok) {
      // Plan B: si Meta no admite la plantilla en respuestas privadas, mandamos el enlace en texto.
      note = `botón rechazado (${dm.error}); enviado en texto`;
      dm = await sendMessage(d.env, d.fetchFn, token, to, textMessage(plainLinkText(rule)));
    }
  } else {
    dm = await sendMessage(d.env, d.fetchFn, token, to, textMessage(rule.dmText));
  }
  if (!dm.ok) {
    // El privado no se puede entregar (p. ej. la cuenta no admite solicitudes de mensaje):
    // damos el enlace en una respuesta pública al comentario.
    if (isDeliveryRefusal(dm.error)) {
      const pub = await sendPublicReply(d.env, d.fetchFn, token, commentId, DM_BLOCKED_REPLY);
      await d.store.recordSend({ commentId, mediaId, now, ok: false, error: `${dm.error}; ${pub.ok ? "enlace enviado en respuesta pública" : `respuesta pública fallida (${pub.error})`}`, publicReplyOk: pub.ok });
      return;
    }
    await d.store.recordSend({ commentId, mediaId, now, ok: false, error: dm.error });
    return;
  }
  if (rule.publicReplies.length === 0) {
    await d.store.recordSend({ commentId, mediaId, now, ok: true, error: note, publicReplyOk: null });
    return;
  }
  const text = rule.publicReplies[(await d.store.countOkSends(mediaId)) % rule.publicReplies.length];
  const pub = await sendPublicReply(d.env, d.fetchFn, token, commentId, text);
  await d.store.recordSend({ commentId, mediaId, now, ok: true, error: note ?? (pub.ok ? undefined : pub.error), publicReplyOk: pub.ok });
}

interface PostbackEvent {
  sender?: { id?: string };
  timestamp?: number;
  postback?: { mid?: string; payload?: string };
}

/** El usuario pulsó el botón: le mandamos el enlace en un mensaje con botón de descarga. */
export async function processPostback(d: Deps, ownId: string, entryId: string, ev: PostbackEvent): Promise<void> {
  const payload = ev.postback?.payload;
  const senderId = ev.sender?.id;
  if (!payload?.startsWith(POSTBACK_PREFIX) || !senderId || senderId === ownId || senderId === entryId) return;
  const mediaId = payload.slice(POSTBACK_PREFIX.length) || "unknown";
  const key = "pb:" + (ev.postback?.mid ?? `${senderId}:${ev.timestamp ?? ""}`);
  const now = d.now();
  if (!(await d.store.claimComment(key, now))) return;

  const rule = await loadRule(d, mediaId);
  const token = await currentToken(d);
  const to = { id: senderId };
  let res = await sendMessage(d.env, d.fetchFn, token, to, buttonMessage(rule.linkText, { type: "web_url", title: rule.linkButtonText, url: rule.linkUrl }));
  let note: string | undefined;
  if (!res.ok) {
    note = `botón de descarga rechazado (${res.error}); enviado en texto`;
    res = await sendMessage(d.env, d.fetchFn, token, to, textMessage(plainLinkText(rule)));
  }
  await d.store.recordSend({ commentId: key, mediaId, now, ok: res.ok, error: res.ok ? note : res.error });
}

export async function handleWebhookPost(request: Request, d: Deps): Promise<Response> {
  const raw = await request.text();
  if (!(await verifySignature(d.env.IG_APP_SECRET, raw, request.headers.get("X-Hub-Signature-256")))) {
    return new Response("Invalid signature", { status: 401 });
  }
  let payload: any;
  try {
    payload = JSON.parse(raw);
  } catch {
    return new Response("Bad request", { status: 400 });
  }
  if (payload?.object !== "instagram") return new Response("ok", { status: 200 });
  for (const entry of payload.entry ?? []) {
    for (const ev of entry.messaging ?? []) {
      if (ev?.postback) d.waitUntil(processPostback(d, d.env.IG_ACCOUNT_ID, String(entry.id ?? ""), ev).catch((e) => console.error("processPostback", e)));
    }
    for (const change of entry.changes ?? []) {
      if (change.field !== "comments") continue;
      d.waitUntil(processComment(d, d.env.IG_ACCOUNT_ID, String(entry.id ?? ""), change.value ?? {}).catch((e) => console.error("processComment", e)));
    }
  }
  return new Response("ok", { status: 200 });
}

export async function handleStats(request: Request, d: Deps): Promise<Response> {
  const given = request.headers.get("X-Stats-Secret") ?? "";
  if (!d.env.STATS_SECRET || !timingSafeEqual(given, d.env.STATS_SECRET)) return new Response("Unauthorized", { status: 401 });
  const byMedia = await d.store.statsByMedia();
  const total = byMedia.reduce((n, m) => n + m.sent, 0);
  const refreshedAt = await d.store.getKv("token_refreshed_at");
  const lastError = await d.store.getKv("token_refresh_error");
  return Response.json({ total_sent: total, by_media: byMedia, token_refreshed_at: refreshedAt, token_refresh_error: lastError });
}

/** Solo los tokens de Instagram Login (graph.instagram.com) se renuevan; los de usuario del sistema (Unified) no. */
export function supportsRefresh(env: Env): boolean {
  return (env.GRAPH_HOST ?? "https://graph.instagram.com").includes("graph.instagram.com");
}

/** Cron: renueva el token y lo guarda. */
export async function refreshStoredToken(d: Deps): Promise<void> {
  const now = d.now();
  if (!supportsRefresh(d.env)) return;
  const res = await refreshToken(d.env, d.fetchFn, await currentToken(d));
  if (res.ok && typeof res.data?.access_token === "string") {
    await d.store.setKv(TOKEN_KEY, res.data.access_token, now);
    await d.store.setKv("token_refreshed_at", String(now), now);
    await d.store.setKv("token_refresh_error", "", now);
  } else {
    await d.store.setKv("token_refresh_error", res.ok ? "respuesta sin access_token" : res.error, now);
  }
}
