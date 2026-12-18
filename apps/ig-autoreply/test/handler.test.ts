import { describe, expect, it } from "vitest";
import { handleStats, handleWebhookPost, refreshStoredToken, verifyChallenge, type Deps } from "../src/handler";
import { mentionsLink } from "../src/match";
import { hmacSha256Hex } from "../src/signature";
import { DM_BLOCKED_REPLY, PUBLIC_REPLIES } from "../src/texts";
import { handleAdmin } from "../src/admin";
import type { Env, Rule, Store } from "../src/types";

const SECRET = "app-secret";
const env: Env = { DB: {} as D1Database, IG_APP_SECRET: SECRET, IG_VERIFY_TOKEN: "verify", IG_ACCESS_TOKEN: "tok0", STATS_SECRET: "stats", IG_ACCOUNT_ID: "999" };

function memStore(): Store & { kv: Map<string, string>; sends: any[]; rules: Map<string, Rule> } {
  const rules = new Map<string, Rule>();
  const claimed = new Set<string>();
  const kv = new Map<string, string>();
  const sends: any[] = [];
  return {
    kv,
    sends,
    rules,
    async getRule(id) { return rules.get(id) ?? null; },
    async listRules() { return [...rules.values()]; },
    async upsertRule(r) { rules.set(r.media_id, r); },
    async deleteRule(id) { rules.delete(id); },
    async recentSends(n) { return sends.slice(-n).map((s) => ({ comment_id: s.commentId, media_id: s.mediaId, sent_at: s.now, ok: s.ok ? 1 : 0, error: s.error ?? null, public_reply_ok: null })); },
    async claimComment(id) { if (claimed.has(id)) return false; claimed.add(id); return true; },
    async firstSendAt() { return sends.length ? Math.min(...sends.map((x) => x.now)) : null; },
    async prune() {},
    async releaseComment(id) { claimed.delete(id); },
    async sendStatus(ids) {
      const out: Record<string, "ok" | "failed"> = {};
      for (const id of ids) {
        const rows = sends.filter((s) => s.commentId === id);
        if (rows.length) out[id] = rows.some((s) => s.ok) ? "ok" : "failed";
      }
      return out;
    },
    async countOkSends(m) { return sends.filter((s) => s.ok && s.mediaId === m && !s.commentId.startsWith("pb:")).length; },
    async recordSend(r) { sends.push(r); },
    async getKv(k) { return kv.get(k) ?? null; },
    async setKv(k, v) { kv.set(k, v); },
    async statsByMedia() {
      const m = new Map<string, any>();
      for (const s of sends) {
        const e = m.get(s.mediaId) ?? { media_id: s.mediaId, sent: 0, clicks: 0, failed: 0, last_at: 0 };
        if (!s.ok) e.failed++;
        else if (s.commentId.startsWith("pb:")) e.clicks++;
        else e.sent++;
        m.set(s.mediaId, e);
      }
      return [...m.values()];
    },
  };
}

function setup(fetchImpl?: (url: string, init: RequestInit) => Response) {
  const calls: { url: string; init: RequestInit }[] = [];
  const pending: Promise<unknown>[] = [];
  const store = memStore();
  const fetchFn = (async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return fetchImpl ? fetchImpl(url, init) : Response.json({ ok: true, access_token: "tok1" });
  }) as unknown as typeof fetch;
  const d: Deps = { env, store, fetchFn, now: () => 1000, waitUntil: (p) => void pending.push(p) };
  return { d, calls, store, flush: () => Promise.all(pending) };
}

const comment = (id: string, text: string, from = "42", media = "m1") => ({
  object: "instagram",
  entry: [{ id: "999", changes: [{ field: "comments", value: { id, text, from: { id: from }, media: { id: media } } }] }],
});

async function post(d: Deps, body: unknown, sig?: string) {
  const raw = JSON.stringify(body);
  const header = sig ?? "sha256=" + (await hmacSha256Hex(SECRET, raw));
  return handleWebhookPost(new Request("https://x/webhook", { method: "POST", body: raw, headers: { "X-Hub-Signature-256": header } }), d);
}

describe("verificación GET", () => {
  const u = (q: string) => new URL("https://x/webhook?" + q);
  it("devuelve el challenge con el token correcto", async () => {
    const r = verifyChallenge(u("hub.mode=subscribe&hub.verify_token=verify&hub.challenge=123"), env);
    expect(r.status).toBe(200);
    expect(await r.text()).toBe("123");
  });
  it("rechaza token incorrecto o modo distinto", () => {
    expect(verifyChallenge(u("hub.mode=subscribe&hub.verify_token=nope&hub.challenge=1"), env).status).toBe(403);
    expect(verifyChallenge(u("hub.mode=x&hub.verify_token=verify&hub.challenge=1"), env).status).toBe(403);
  });
});

describe("firma", () => {
  it("rechaza firma inválida o ausente sin llamar a Meta", async () => {
    const { d, calls, flush } = setup();
    expect((await post(d, comment("c1", "LINK"), "sha256=deadbeef")).status).toBe(401);
    const noSig = await handleWebhookPost(new Request("https://x/webhook", { method: "POST", body: "{}" }), d);
    expect(noSig.status).toBe(401);
    await flush();
    expect(calls).toHaveLength(0);
  });
});

describe("filtro de «link»", () => {
  it.each([["LINK", true], ["link!", true], ["Quiero el LÍNK por favor", true], ["me pasas el link?", true], ["LINK porfa 🙏", true], ["linkkk", true], ["hola", false]])("%s -> %s", (t, e) => {
    expect(mentionsLink(t)).toBe(e);
  });
  it("ignora comentarios sin «link» y los de la propia cuenta", async () => {
    const { d, calls, flush } = setup();
    await post(d, comment("c1", "qué bonito"));
    await post(d, comment("c2", "LINK", "999"));
    await flush();
    expect(calls).toHaveLength(0);
  });
});

describe("envío", () => {
  it("responde 200 y envía el primer mensaje con botón (recipient.comment_id) y la respuesta pública", async () => {
    const { d, calls, store, flush } = setup();
    expect((await post(d, comment("c1", "LINK"))).status).toBe(200);
    await flush();
    expect(calls).toHaveLength(2);
    expect(calls[0].url).toBe("https://graph.instagram.com/v27.0/999/messages");
    const dm = JSON.parse(calls[0].init.body as string);
    expect(dm.recipient).toEqual({ comment_id: "c1" });
    const tpl = dm.message.attachment.payload;
    expect(tpl.template_type).toBe("button");
    expect(tpl.text).toContain("Pulsa el botón");
    expect(tpl.buttons).toEqual([{ type: "postback", title: "Obtener el enlace", payload: "get_link:m1" }]);
    expect(calls[1].url).toBe("https://graph.instagram.com/v27.0/c1/replies");
    expect(store.sends[0]).toMatchObject({ mediaId: "m1", ok: true });
  });

  it("plan B: si Meta rechaza la plantilla, manda el enlace en texto", async () => {
    const { d, calls, store, flush } = setup((_u, init) => {
      const b = JSON.parse(init.body as string);
      return b.message?.attachment ? Response.json({ error: { code: 100, message: "template" } }, { status: 400 }) : Response.json({ ok: true });
    });
    await post(d, comment("c1", "LINK"));
    await flush();
    const msgs = calls.filter((c) => c.url.endsWith("/messages")).map((c) => JSON.parse(c.init.body as string).message);
    expect(msgs).toHaveLength(2);
    expect(msgs[1].text).toContain("https://libretracks.com/es/download");
    expect(store.sends[0]).toMatchObject({ ok: true });
    expect(store.sends[0].error).toContain("botón rechazado");
    expect(calls.some((c) => c.url.endsWith("/replies"))).toBe(true);
  });

  it("es idempotente: el mismo comentario reentregado no repite nada", async () => {
    const { d, calls, flush } = setup();
    await post(d, comment("c1", "LINK"));
    await post(d, comment("c1", "LINK"));
    await flush();
    expect(calls).toHaveLength(2);
  });

  it("rota las respuestas públicas", async () => {
    const { d, calls, flush } = setup();
    for (let i = 0; i < 5; i++) await post(d, comment("c" + i, "LINK")), await flush();
    const publics = calls.filter((c) => c.url.endsWith("/replies")).map((c) => JSON.parse(c.init.body as string).message);
    expect(publics.slice(0, 4)).toEqual([...PUBLIC_REPLIES]);
    expect(publics[4]).toBe(PUBLIC_REPLIES[0]);
  });

  it("si el DM falla, lo registra y no responde en público", async () => {
    const { d, calls, store, flush } = setup(() => Response.json({ error: { code: 10, message: "nope" } }, { status: 400 }));
    await post(d, comment("c1", "LINK"));
    await flush();
    expect(calls).toHaveLength(2); // botón y plan B en texto, ambos rechazados
    expect(calls.some((c) => c.url.endsWith("/replies"))).toBe(false);
    expect(store.sends[0]).toMatchObject({ ok: false, error: "10: nope" });
  });

  it("si el destinatario no admite mensajes, responde en público con el enlace", async () => {
    const { d, calls, store, flush } = setup((u) =>
      u.endsWith("/messages") ? Response.json({ error: { code: 100, message: "cannot receive" } }, { status: 400 }) : Response.json({ ok: true }),
    );
    await post(d, comment("c1", "LINK"));
    await flush();
    const publics = calls.filter((c) => c.url.endsWith("/replies")).map((c) => JSON.parse(c.init.body as string).message);
    expect(publics).toEqual([DM_BLOCKED_REPLY]);
    expect(store.sends[0]).toMatchObject({ ok: false, publicReplyOk: true });
  });
});

describe("/stats y renovación", () => {
  it("exige la cabecera y cuenta por reel", async () => {
    const { d, flush } = setup();
    await post(d, comment("c1", "LINK", "42", "mA"));
    await post(d, comment("c2", "link", "43", "mA"));
    await post(d, comment("c3", "link", "44", "mB"));
    await flush();
    expect((await handleStats(new Request("https://x/stats"), d)).status).toBe(401);
    const r = await handleStats(new Request("https://x/stats", { headers: { "X-Stats-Secret": "stats" } }), d);
    const j: any = await r.json();
    expect(j.total_sent).toBe(3);
    expect(j.by_media.find((m: any) => m.media_id === "mA").sent).toBe(2);
  });

  it("con token de usuario del sistema (graph.facebook.com) el cron no renueva nada", async () => {
    const { d, calls } = setup();
    await refreshStoredToken({ ...d, env: { ...env, GRAPH_HOST: "https://graph.facebook.com" } });
    expect(calls).toHaveLength(0);
  });

  it("usa graph.facebook.com para el DM cuando se configura así", async () => {
    const { d, calls, flush } = setup();
    const d2 = { ...d, env: { ...env, GRAPH_HOST: "https://graph.facebook.com" } };
    await post(d2, comment("c1", "LINK"));
    await flush();
    expect(calls[0].url).toBe("https://graph.facebook.com/v27.0/999/messages");
  });

  it("el cron guarda el token renovado y el siguiente envío lo usa", async () => {
    const { d, calls, store, flush } = setup();
    await refreshStoredToken(d);
    expect(store.kv.get("ig_access_token")).toBe("tok1");
    expect(calls[0].url).toContain("refresh_access_token");
    await post(d, comment("c1", "LINK"));
    await flush();
    expect((calls[1].init.headers as Record<string, string>).Authorization).toBe("Bearer tok1");
  });
});

describe("reglas por reel (/admin)", () => {
  const admin = (d: Deps, method: string, path: string, body?: unknown, key = "stats") =>
    handleAdmin(new Request("https://x" + path, { method, headers: { "X-Stats-Secret": key }, body: body ? JSON.stringify(body) : undefined }), d, new URL("https://x" + path));

  it("la página es pública pero la API exige la clave", async () => {
    const { d } = setup();
    expect((await admin(d, "GET", "/admin")).headers.get("content-type")).toContain("text/html");
    expect((await admin(d, "GET", "/")).headers.get("content-type")).toContain("text/html");
    expect((await admin(d, "GET", "/admin/api/state", undefined, "mala")).status).toBe(401);
    expect((await admin(d, "PUT", "/admin/api/rules/1", {}, "mala")).status).toBe(401);
  });

  it("una regla propia cambia palabra clave, DM y respuestas; otro reel usa los valores por defecto", async () => {
    const { d, calls, flush } = setup();
    expect((await admin(d, "PUT", "/admin/api/rules/m1", { keywords: "enlace", dm_text: "Hola personalizado", public_replies: ["Listo"] })).status).toBe(400); // id no numérico
    expect((await admin(d, "PUT", "/admin/api/rules/111", { mode: "direct", keywords: "Enlace, descarga", dm_text: "Hola personalizado", public_replies: ["Listo"] })).status).toBe(200);
    await post(d, comment("c1", "LINK", "42", "111")); // «link» ya no vale en este reel
    await post(d, comment("c2", "dónde está el ENLACE?", "42", "111"));
    await post(d, comment("c3", "LINK", "42", "222")); // sin regla propia
    await flush();
    const dms = calls.filter((c) => c.url.endsWith("/messages")).map((c) => JSON.parse(c.init.body as string).message);
    expect(dms).toHaveLength(2);
    expect(dms[0].text).toBe("Hola personalizado");
    expect(dms[1].attachment.payload.text).toContain("Pulsa el botón"); // sin regla propia: flujo con botón por defecto
    expect(JSON.parse(calls.find((c) => c.url.endsWith("/c2/replies"))!.init.body as string).message).toBe("Listo");
  });

  it("desactivar un reel lo silencia, [] quita la respuesta pública y la regla '*' se hereda", async () => {
    const { d, calls, flush } = setup();
    await admin(d, "PUT", "/admin/api/rules/111", { enabled: false });
    await admin(d, "PUT", "/admin/api/rules/*", { mode: "direct", dm_text: "Por defecto", public_replies: [] });
    await post(d, comment("c1", "LINK", "42", "111"));
    await post(d, comment("c2", "LINK", "42", "222"));
    await flush();
    expect(calls).toHaveLength(1);
    expect(JSON.parse(calls[0].init.body as string).message.text).toBe("Por defecto");
  });

  it("rechaza textos demasiado largos y permite quitar la regla", async () => {
    const { d, store } = setup();
    expect((await admin(d, "PUT", "/admin/api/rules/111", { dm_text: "x".repeat(1001) })).status).toBe(400);
    await admin(d, "PUT", "/admin/api/rules/111", { keywords: "a" });
    expect(store.rules.has("111")).toBe(true);
    await admin(d, "DELETE", "/admin/api/rules/111");
    expect(store.rules.has("111")).toBe(false);
  });
});

describe("flujo con botón: pulsación y configuración", () => {
  const postback = (sender: string, mid: string, payload = "get_link:m1") => ({
    object: "instagram",
    entry: [{ id: "999", messaging: [{ sender: { id: sender }, recipient: { id: "999" }, timestamp: 1, postback: { mid, title: "Obtener el enlace", payload } }] }],
  });
  const putRule = (d: Deps, id: string, body: unknown) =>
    handleAdmin(new Request("https://x/admin/api/rules/" + id, { method: "PUT", headers: { "X-Stats-Secret": "stats" }, body: JSON.stringify(body) }), d, new URL("https://x/admin/api/rules/" + id));

  it("al pulsar el botón envía el enlace al usuario con un botón de descarga, una sola vez", async () => {
    const { d, calls, store, flush } = setup();
    await post(d, postback("42", "mid1"));
    await post(d, postback("42", "mid1")); // reentrega
    await flush();
    expect(calls).toHaveLength(1);
    const body = JSON.parse(calls[0].init.body as string);
    expect(body.recipient).toEqual({ id: "42" });
    expect(body.message.attachment.payload.buttons).toEqual([{ type: "web_url", title: "Descarga LibreTracks", url: "https://libretracks.com/es/download" }]);
    expect(store.sends[0]).toMatchObject({ commentId: "pb:mid1", mediaId: "m1", ok: true });
  });

  it("ignora payloads ajenos y a la propia cuenta", async () => {
    const { d, calls, flush } = setup();
    await post(d, postback("42", "m2", "otra_cosa"));
    await post(d, postback("999", "m3"));
    await flush();
    expect(calls).toHaveLength(0);
  });

  it("usa el enlace y los textos configurados para ese reel", async () => {
    const { d, calls, flush } = setup();
    expect((await putRule(d, "111", { link_url: "https://example.com/x", link_text: "Tu enlace", link_button_text: "Abrir", button_text: "Quiero", intro_text: "Hola, pulsa" })).status).toBe(200);
    await post(d, comment("c1", "LINK", "42", "111"));
    await post(d, postback("42", "mid9", "get_link:111"));
    await flush();
    const first = JSON.parse(calls[0].init.body as string).message.attachment.payload;
    expect(first.text).toBe("Hola, pulsa");
    expect(first.buttons[0].title).toBe("Quiero");
    const second = JSON.parse(calls.find((c) => (JSON.parse((c.init.body as string) ?? "{}").recipient ?? {}).id === "42")!.init.body as string).message.attachment.payload;
    expect(second.text).toBe("Tu enlace");
    expect(second.buttons[0]).toMatchObject({ title: "Abrir", url: "https://example.com/x" });
  });

  it("valida botones de más de 20 caracteres, enlaces sin https y tipo inválido", async () => {
    const { d } = setup();
    expect((await putRule(d, "111", { button_text: "x".repeat(21) })).status).toBe(400);
    expect((await putRule(d, "111", { link_url: "http://example.com" })).status).toBe(400);
    expect((await putRule(d, "111", { mode: "otro" })).status).toBe(400);
    expect((await putRule(d, "111", { intro_text: "x".repeat(641) })).status).toBe(400);
  });

  it("las estadísticas cuentan los enlaces abiertos aparte", async () => {
    const { d, flush } = setup();
    await post(d, comment("c1", "LINK", "42", "mA"));
    await post(d, postback("42", "mid1", "get_link:mA"));
    await flush();
    const r = await handleStats(new Request("https://x/stats", { headers: { "X-Stats-Secret": "stats" } }), d);
    const j: any = await r.json();
    expect(j.by_media.find((m: any) => m.media_id === "mA")).toMatchObject({ sent: 1, clicks: 1 });
  });
});

describe("comentarios sin respuesta", () => {
  const NOW = Date.parse("2026-12-15T12:00:00Z");
  const igFetch = (comments: object[]) => (url: string) => {
    if (url.includes("/comments?")) return Response.json({ data: comments });
    if (url.includes("fields=username")) return Response.json({ username: "libretracks" });
    return Response.json({ ok: true });
  };
  const call = (d: Deps, method: string, path: string, body?: unknown) =>
    handleAdmin(new Request("https://x" + path, { method, headers: { "X-Stats-Secret": "stats" }, body: body ? JSON.stringify(body) : undefined }), { ...d, now: () => NOW }, new URL("https://x" + path));
  const cs = [
    { id: "1001", text: "LINK", username: "ana", timestamp: "2026-12-15T08:00:00+0000" },
    { id: "1002", text: "qué bonito", username: "bea", timestamp: "2026-12-15T08:00:00+0000" },
    { id: "1003", text: "link porfa", username: "libretracks", timestamp: "2026-12-15T08:00:00+0000" }, // propio
    { id: "1004", text: "LINK", username: "cris", timestamp: "2026-12-01T08:00:00+0000" }, // caducado
    { id: "1005", text: "link", username: "dani", timestamp: "2026-12-15T09:00:00+0000" },
  ];

  it("lista solo los que activan la regla, sin los propios, con su estado", async () => {
    const { d, store } = setup(igFetch(cs));
    store.sends.push({ commentId: "1005", mediaId: "5", ok: true, now: 1 });
    const j: any = await (await call(d, "GET", "/admin/api/missed?media_id=5")).json();
    expect(j.comments.map((c: any) => [c.id, c.status, c.expired])).toEqual([["1001", "none", false], ["1004", "none", true], ["1005", "ok", false]]);
  });

  it("responde a uno sin respuesta; los caducados dan 409 y la API exige clave", async () => {
    const { d, calls, store } = setup(igFetch(cs));
    const r = await call(d, "POST", "/admin/api/missed/reply", { comment_id: "1001", media_id: "5" });
    expect(((await r.json()) as any).status).toBe("ok");
    expect(calls.some((c) => c.url.endsWith("/messages"))).toBe(true);
    expect(store.sends.some((s) => s.commentId === "1001" && s.ok)).toBe(true);
    expect((await call(d, "POST", "/admin/api/missed/reply", { comment_id: "1004", media_id: "5" })).status).toBe(409);
    expect((await call(d, "POST", "/admin/api/missed/reply", { comment_id: "9", media_id: "5" })).status).toBe(404);
    const noKey = await handleAdmin(new Request("https://x/admin/api/missed?media_id=5"), d, new URL("https://x/admin/api/missed?media_id=5"));
    expect(noKey.status).toBe(401);
  });

  it("marca como respondidos por otra herramienta los que ya tienen respuesta pública de la cuenta", async () => {
    const withReply = [
      { id: "2001", text: "LINK", username: "ana", timestamp: "2026-12-15T08:00:00+0000", replies: { data: [{ username: "libretracks" }] } },
      { id: "2002", text: "LINK", username: "bea", timestamp: "2026-12-15T08:00:00+0000", replies: { data: [{ username: "otra" }] } },
    ];
    const { d } = setup(igFetch(withReply));
    const j: any = await (await call(d, "GET", "/admin/api/missed?media_id=5")).json();
    expect(j.comments.map((c: any) => [c.id, c.status])).toEqual([["2001", "external"], ["2002", "none"]]);
  });

  it("la fecha de corte marca como anteriores los comentarios previos al Worker", async () => {
    const { d } = setup(igFetch(cs));
    const cutoff = Date.parse("2026-12-10T00:00:00Z");
    expect((await call(d, "POST", "/admin/api/settings", { since: "mañana" })).status).toBe(400);
    expect((await call(d, "POST", "/admin/api/settings", { since: cutoff })).status).toBe(200);
    const j: any = await (await call(d, "GET", "/admin/api/missed?media_id=5")).json();
    expect(j.since).toBe(cutoff);
    expect(j.comments.map((c: any) => [c.id, c.old])).toEqual([["1001", false], ["1004", true], ["1005", false]]);
    await call(d, "POST", "/admin/api/settings", { since: null }); // vuelve al primer envío del Worker
    expect(((await (await call(d, "GET", "/admin/api/missed?media_id=5")).json()) as any).since).toBe(0);
  });
});
