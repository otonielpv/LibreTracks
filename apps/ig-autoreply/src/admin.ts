import { ADMIN_HTML } from "./adminPage";
import { getOwnUsername, listComments, listMedia } from "./graph";
import { currentToken, effectiveRule, processComment, type Deps } from "./handler";
import { matchesKeywords } from "./match";
import { timingSafeEqual } from "./signature";
import { DEFAULTS } from "./texts";
import { DEFAULT_RULE_ID, type Rule } from "./types";

const MAX_DM = 1000;
const MAX_PUBLIC = 300;
const MAX_TEMPLATE = 640;
const MAX_BUTTON = 20;

export function isAuthorized(request: Request, secret: string): boolean {
  return !!secret && timingSafeEqual(request.headers.get("X-Stats-Secret") ?? "", secret);
}

/** Valida y normaliza el cuerpo de una regla. Devuelve error en texto o la regla. */
export function parseRuleInput(mediaId: string, body: any): Rule | string {
  if (!body || typeof body !== "object") return "Cuerpo inválido";
  const str = (v: unknown) => (typeof v === "string" && v.trim() ? v.trim() : null);
  const dm = str(body.dm_text);
  if (dm && dm.length > MAX_DM) return `El DM supera ${MAX_DM} caracteres`;
  let replies: string[] | null = null;
  if (body.public_replies != null) {
    if (!Array.isArray(body.public_replies)) return "public_replies debe ser una lista";
    replies = body.public_replies.filter((r: unknown): r is string => typeof r === "string").map((r: string) => r.trim()).filter(Boolean);
    if (replies!.some((r) => r.length > MAX_PUBLIC)) return `Una respuesta pública supera ${MAX_PUBLIC} caracteres`;
  }
  const intro = str(body.intro_text);
  const linkText = str(body.link_text);
  if ((intro && intro.length > MAX_TEMPLATE) || (linkText && linkText.length > MAX_TEMPLATE)) return `Los mensajes con botón admiten ${MAX_TEMPLATE} caracteres como máximo`;
  const buttonText = str(body.button_text);
  const linkButton = str(body.link_button_text);
  if ((buttonText && buttonText.length > MAX_BUTTON) || (linkButton && linkButton.length > MAX_BUTTON)) return `El texto de un botón admite ${MAX_BUTTON} caracteres como máximo`;
  const url = str(body.link_url);
  if (url && !/^https:\/\/[^\s]+$/i.test(url)) return "El enlace debe empezar por https://";
  const mode = body.mode == null || body.mode === "" ? null : body.mode;
  if (mode !== null && mode !== "button" && mode !== "direct") return "Tipo de respuesta inválido";
  return {
    media_id: mediaId,
    label: str(body.label)?.slice(0, 80) ?? null,
    keywords: str(body.keywords),
    mode,
    dm_text: dm,
    intro_text: intro,
    button_text: buttonText,
    link_text: linkText,
    link_button_text: linkButton,
    link_url: url,
    public_replies: replies,
    enabled: body.enabled !== false,
  };
}

export async function handleAdmin(request: Request, d: Deps, url: URL): Promise<Response> {
  if ((url.pathname === "/admin" || url.pathname === "/") && request.method === "GET") {
    return new Response(ADMIN_HTML, { headers: { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store", "X-Robots-Tag": "noindex" } });
  }
  if (!isAuthorized(request, d.env.STATS_SECRET)) return new Response("Unauthorized", { status: 401 });

  if (url.pathname === "/admin/api/state" && request.method === "GET") {
    return Response.json({
      rules: await d.store.listRules(),
      defaults: DEFAULTS,
      stats: await d.store.statsByMedia(),
      recent: await d.store.recentSends(40),
      token_refreshed_at: await d.store.getKv("token_refreshed_at"),
      token_refresh_error: await d.store.getKv("token_refresh_error"),
    });
  }

  if (url.pathname === "/admin/api/media" && request.method === "GET") {
    const media = await listMedia(d.env, d.fetchFn, await currentToken(d), url.searchParams.get("after") ?? undefined);
    if (!media.ok) return Response.json({ media: [], next: null, error: media.error });
    return Response.json({ media: media.data.data ?? [], next: media.data.paging?.next ? media.data.paging?.cursors?.after ?? null : null, error: null });
  }

  if (url.pathname === "/admin/api/missed" && request.method === "GET") {
    const mediaId = url.searchParams.get("media_id") ?? "";
    if (!/^\d+$/.test(mediaId)) return new Response("media_id inválido", { status: 400 });
    return Response.json(await findComments(d, mediaId));
  }
  if (url.pathname === "/admin/api/missed/reply" && request.method === "POST") {
    const body: any = await request.json().catch(() => null);
    const commentId = String(body?.comment_id ?? "");
    const mediaId = String(body?.media_id ?? "");
    if (!/^\d+$/.test(commentId) || !/^\d+$/.test(mediaId)) return new Response("Ids inválidos", { status: 400 });
    // Se vuelve a pedir el comentario a Instagram: no nos fiamos del texto que mande el navegador.
    const found = (await findComments(d, mediaId)).comments.find((c) => c.id === commentId);
    if (!found) return new Response("Comentario no encontrado", { status: 404 });
    if (found.expired) return new Response("Han pasado más de 7 días: Instagram ya no permite responder", { status: 409 });
    await d.store.releaseComment(commentId);
    await processComment(d, d.env.IG_ACCOUNT_ID, d.env.IG_ACCOUNT_ID, { id: commentId, text: found.text, media: { id: mediaId } }, true);
    return Response.json({ status: (await d.store.sendStatus([commentId]))[commentId] ?? "none" });
  }

  if (url.pathname === "/admin/api/settings" && request.method === "POST") {
    const body: any = await request.json().catch(() => null);
    const since = body?.since;
    if (since !== null && !(typeof since === "number" && Number.isFinite(since) && since >= 0)) return new Response("Fecha inválida", { status: 400 });
    await d.store.setKv(SINCE_KEY, since === null ? "" : String(Math.floor(since)), d.now());
    return Response.json({ since: await getSince(d) });
  }

  const m = url.pathname.match(/^\/admin\/api\/rules\/([^/]+)$/);
  if (m) {
    const id = decodeURIComponent(m[1]);
    if (id !== DEFAULT_RULE_ID && !/^\d+$/.test(id)) return new Response("Id de reel inválido", { status: 400 });
    if (request.method === "PUT") {
      const rule = parseRuleInput(id, await request.json().catch(() => null));
      if (typeof rule === "string") return new Response(rule, { status: 400 });
      await d.store.upsertRule(rule, d.now());
      return Response.json(rule);
    }
    if (request.method === "DELETE") {
      await d.store.deleteRule(id);
      return Response.json({ ok: true });
    }
  }
  return new Response("Not found", { status: 404 });
}

export interface FoundComment {
  id: string;
  text: string;
  username: string;
  timestamp: string;
  /** ok = respondido por el Worker; external = la cuenta ya respondió en público (p. ej. ManyChat); failed = el Worker lo intentó y falló; none = sin respuesta. */
  status: "ok" | "external" | "failed" | "none";
  /** Anterior a la fecha de corte (cuando aún respondía otra herramienta). */
  old: boolean;
  expired: boolean;
}

const WEEK = 7 * 24 * 3600_000;
const SINCE_KEY = "scan_since";

/** Comentarios de un reel que activan su regla, con su estado de respuesta. */
export async function getSince(d: Deps): Promise<number> {
  const saved = await d.store.getKv(SINCE_KEY);
  if (saved) return Number(saved);
  return (await d.store.firstSendAt()) ?? 0;
}

export async function findComments(d: Deps, mediaId: string): Promise<{ comments: FoundComment[]; error: string | null; since: number; stats?: { total: number; own: number; nomatch: number; hasMore: boolean; others: { username: string; text: string }[] } }> {
  const since = await getSince(d);
  const token = await currentToken(d);
  const res = await listComments(d.env, d.fetchFn, token, mediaId);
  if (!res.ok) return { comments: [], error: res.error, since };
  const me = await getOwnUsername(d.env, d.fetchFn, token);
  const ownName = me.ok ? String(me.data.username ?? "").toLowerCase() : "";
  const rule = effectiveRule(await d.store.getRule(mediaId), await d.store.getRule(DEFAULT_RULE_ID));
  const all = (res.data.data ?? []) as any[];
  const ownCount = all.filter((c) => String(c.username ?? "").toLowerCase() === ownName).length;
  const matching = all.filter((c) => typeof c.text === "string" && matchesKeywords(c.text, rule.keywords) && String(c.username ?? "").toLowerCase() !== ownName);
  const status = await d.store.sendStatus(matching.map((c) => String(c.id)));
  const now = d.now();
  return {
    error: null,
    since,
    stats: { total: all.length, own: ownCount, nomatch: all.length - ownCount - matching.length, hasMore: Boolean(res.data.paging?.next), others: all.filter((c) => !matching.includes(c)).map((c) => ({ username: String(c.username ?? ""), text: String(c.text ?? "(sin texto)") })) },
    comments: matching.map((c) => {
      const own = ((c.replies?.data ?? []) as any[]).some((r) => String(r.username ?? "").toLowerCase() === ownName);
      const st = status[String(c.id)] ?? (own ? "external" : "none");
      return {
      id: String(c.id),
      text: c.text,
      username: String(c.username ?? ""),
      timestamp: String(c.timestamp ?? ""),
      status: st,
      old: Date.parse(String(c.timestamp ?? "")) < since,
      expired: now - Date.parse(String(c.timestamp ?? "")) > WEEK,
      } as FoundComment;
    }),
  };
}
