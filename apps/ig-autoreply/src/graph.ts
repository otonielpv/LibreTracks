import type { Env } from "./types";

export type GraphResult = { ok: true; data: any } | { ok: false; error: string };

async function call(env: Env, fetchFn: typeof fetch, url: string, init: RequestInit): Promise<GraphResult> {
  try {
    const res = await fetchFn(url, init);
    const data: any = await res.json().catch(() => ({}));
    if (!res.ok || data?.error) {
      const e = data?.error;
      return { ok: false, error: e ? `${e.code ?? res.status}: ${e.message ?? "error"}` : `HTTP ${res.status}` };
    }
    return { ok: true, data };
  } catch (err) {
    return { ok: false, error: `network: ${err instanceof Error ? err.message : String(err)}` };
  }
}

function base(env: Env): string {
  return `${env.GRAPH_HOST ?? "https://graph.instagram.com"}/${env.GRAPH_VERSION ?? "v27.0"}`;
}

export type Button = { type: "postback"; title: string; payload: string } | { type: "web_url"; title: string; url: string };

export function textMessage(text: string) {
  return { text };
}

/** Plantilla de botón de Instagram (texto de hasta 640 caracteres, 1 a 3 botones). */
export function buttonMessage(text: string, button: Button) {
  return { attachment: { type: "template", payload: { template_type: "button", text, buttons: [button] } } };
}

/** POST /{ig-id}/messages. recipient: { comment_id } (respuesta privada) o { id } (tras una pulsación). */
export function sendMessage(env: Env, fetchFn: typeof fetch, token: string, recipient: { comment_id: string } | { id: string }, message: object) {
  return call(env, fetchFn, `${base(env)}/${env.IG_ACCOUNT_ID}/messages`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({ recipient, message }),
  });
}

/** Respuesta pública: POST /{comment-id}/replies. */
export function sendPublicReply(env: Env, fetchFn: typeof fetch, token: string, commentId: string, message: string) {
  return call(env, fetchFn, `${base(env)}/${commentId}/replies`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({ message }),
  });
}

/** Renueva el token de larga duración (>= 24 h de antigüedad, no caducado). */
export function refreshToken(env: Env, fetchFn: typeof fetch, token: string) {
  const host = env.GRAPH_HOST ?? "https://graph.instagram.com";
  return call(env, fetchFn, `${host}/refresh_access_token?grant_type=ig_refresh_token&access_token=${encodeURIComponent(token)}`, { method: "GET" });
}

/** Una página de medios (24), más recientes primero. `after` es el cursor de la página anterior. */
export function listMedia(env: Env, fetchFn: typeof fetch, token: string, after?: string) {
  const fields = "id,caption,media_type,media_product_type,permalink,thumbnail_url,media_url,timestamp";
  const cursor = after ? `&after=${encodeURIComponent(after)}` : "";
  return call(env, fetchFn, `${base(env)}/${env.IG_ACCOUNT_ID}/media?fields=${fields}&limit=24${cursor}`, { headers: { Authorization: `Bearer ${token}` } });
}

/** Comentarios de primer nivel de un medio (hasta 100). */
export function listComments(env: Env, fetchFn: typeof fetch, token: string, mediaId: string) {
  return call(env, fetchFn, `${base(env)}/${mediaId}/comments?fields=id,text,timestamp,username,replies{username}&limit=100`, { headers: { Authorization: `Bearer ${token}` } });
}

export function getOwnUsername(env: Env, fetchFn: typeof fetch, token: string) {
  return call(env, fetchFn, `${base(env)}/${env.IG_ACCOUNT_ID}?fields=username`, { headers: { Authorization: `Bearer ${token}` } });
}
