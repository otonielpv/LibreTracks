import { handleAdmin } from "./admin";
import { handleStats, handleWebhookPost, refreshStoredToken, verifyChallenge, type Deps } from "./handler";
import { d1Store } from "./store";
import type { Env } from "./types";

function deps(env: Env, waitUntil: (p: Promise<unknown>) => void): Deps {
  return { env, store: d1Store(env.DB), fetchFn: fetch, now: () => Date.now(), waitUntil };
}

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    const d = deps(env, (p) => ctx.waitUntil(p));
    if (url.pathname === "/webhook") {
      if (request.method === "GET") return verifyChallenge(url, env);
      if (request.method === "POST") return handleWebhookPost(request, d);
    }
    if (url.pathname === "/stats" && request.method === "GET") return handleStats(request, d);
    if (url.pathname === "/" || url.pathname === "/admin" || url.pathname.startsWith("/admin/")) return handleAdmin(request, d, url);
    return new Response("Not found", { status: 404 });
  },

  async scheduled(_event: ScheduledController, env: Env, ctx: ExecutionContext): Promise<void> {
    const d = deps(env, (p) => ctx.waitUntil(p));
    ctx.waitUntil(refreshStoredToken(d));
    ctx.waitUntil(d.store.prune(d.now()));
  },
};
