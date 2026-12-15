import type { Rule, Store } from "./types";

type RuleRow = { media_id: string; label: string | null; keywords: string | null; dm_text: string | null; mode: string | null; intro_text: string | null; button_text: string | null; link_text: string | null; link_button_text: string | null; link_url: string | null; public_replies: string | null; enabled: number };

const toRule = (r: RuleRow): Rule => ({
  media_id: r.media_id,
  label: r.label,
  keywords: r.keywords,
  mode: r.mode === "button" || r.mode === "direct" ? r.mode : null,
  dm_text: r.dm_text,
  intro_text: r.intro_text,
  button_text: r.button_text,
  link_text: r.link_text,
  link_button_text: r.link_button_text,
  link_url: r.link_url,
  public_replies: r.public_replies == null ? null : JSON.parse(r.public_replies),
  enabled: r.enabled === 1,
});

export function d1Store(db: D1Database): Store {
  return {
    async claimComment(commentId, now) {
      const r = await db.prepare("INSERT OR IGNORE INTO processed_comments (comment_id, created_at) VALUES (?, ?)").bind(commentId, now).run();
      return (r.meta?.changes ?? 0) > 0;
    },
    async countOkSends(mediaId) {
      const row = await db.prepare("SELECT COUNT(*) AS n FROM sends WHERE ok = 1 AND media_id = ? AND comment_id NOT LIKE 'pb:%'").bind(mediaId).first<{ n: number }>();
      return row?.n ?? 0;
    },
    async sendStatus(ids) {
      const out: Record<string, "ok" | "failed"> = {};
      for (let i = 0; i < ids.length; i += 50) {
        const chunk = ids.slice(i, i + 50);
        const r = await db
          .prepare(`SELECT comment_id, MAX(ok) AS ok FROM sends WHERE comment_id IN (${chunk.map(() => "?").join(",")}) GROUP BY comment_id`)
          .bind(...chunk)
          .all<{ comment_id: string; ok: number }>();
        for (const row of r.results ?? []) out[row.comment_id] = row.ok === 1 ? "ok" : "failed";
      }
      return out;
    },
    async firstSendAt() {
      const kept = await db.prepare("SELECT value FROM kv WHERE key = 'first_send_at'").first<{ value: string }>();
      if (kept) return Number(kept.value);
      const row = await db.prepare("SELECT MIN(sent_at) AS t FROM sends").first<{ t: number | null }>();
      return row?.t ?? null;
    },
    async prune(now) {
      // Guardar la fecha del primer envío antes de borrar: es el corte por defecto del escaneo.
      const first = await db.prepare("SELECT MIN(sent_at) AS t FROM sends").first<{ t: number | null }>();
      if (first?.t != null) await db.prepare("INSERT OR IGNORE INTO kv (key, value, updated_at) VALUES ('first_send_at', ?, ?)").bind(String(first.t), now).run();
      const DAY = 24 * 3600_000;
      await db.prepare("DELETE FROM sends WHERE sent_at < ?").bind(now - 90 * DAY).run();
      await db.prepare("DELETE FROM processed_comments WHERE created_at < ?").bind(now - 30 * DAY).run();
    },
    async releaseComment(commentId) {
      await db.prepare("DELETE FROM processed_comments WHERE comment_id = ?").bind(commentId).run();
    },
    async getRule(mediaId) {
      const row = await db.prepare("SELECT * FROM rules WHERE media_id = ?").bind(mediaId).first<RuleRow>();
      return row ? toRule(row) : null;
    },
    async listRules() {
      const r = await db.prepare("SELECT * FROM rules ORDER BY updated_at DESC").all<RuleRow>();
      return (r.results ?? []).map(toRule);
    },
    async upsertRule(rule, now) {
      await db
        .prepare(
          "INSERT INTO rules (media_id, label, keywords, dm_text, mode, intro_text, button_text, link_text, link_button_text, link_url, public_replies, enabled, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(media_id) DO UPDATE SET label = excluded.label, keywords = excluded.keywords, dm_text = excluded.dm_text, mode = excluded.mode, intro_text = excluded.intro_text, button_text = excluded.button_text, link_text = excluded.link_text, link_button_text = excluded.link_button_text, link_url = excluded.link_url, public_replies = excluded.public_replies, enabled = excluded.enabled, updated_at = excluded.updated_at",
        )
        .bind(rule.media_id, rule.label, rule.keywords, rule.dm_text, rule.mode, rule.intro_text, rule.button_text, rule.link_text, rule.link_button_text, rule.link_url, rule.public_replies == null ? null : JSON.stringify(rule.public_replies), rule.enabled ? 1 : 0, now)
        .run();
    },
    async deleteRule(mediaId) {
      await db.prepare("DELETE FROM rules WHERE media_id = ?").bind(mediaId).run();
    },
    async recentSends(limit) {
      const r = await db.prepare("SELECT comment_id, media_id, sent_at, ok, error, public_reply_ok FROM sends ORDER BY id DESC LIMIT ?").bind(limit).all<any>();
      return r.results ?? [];
    },
    async recordSend(r) {
      await db
        .prepare("INSERT INTO sends (comment_id, media_id, sent_at, ok, error, public_reply_ok) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(r.commentId, r.mediaId, r.now, r.ok ? 1 : 0, r.error ?? null, r.publicReplyOk == null ? null : r.publicReplyOk ? 1 : 0)
        .run();
    },
    async getKv(key) {
      const row = await db.prepare("SELECT value FROM kv WHERE key = ?").bind(key).first<{ value: string }>();
      return row?.value ?? null;
    },
    async setKv(key, value, now) {
      await db
        .prepare("INSERT INTO kv (key, value, updated_at) VALUES (?, ?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at")
        .bind(key, value, now)
        .run();
    },
    async statsByMedia() {
      const r = await db
        .prepare("SELECT media_id, SUM(CASE WHEN comment_id NOT LIKE 'pb:%' THEN ok ELSE 0 END) AS sent, SUM(CASE WHEN comment_id LIKE 'pb:%' THEN ok ELSE 0 END) AS clicks, COUNT(*) - SUM(ok) AS failed, MAX(sent_at) AS last_at FROM sends GROUP BY media_id ORDER BY sent DESC")
        .all<{ media_id: string; sent: number; clicks: number; failed: number; last_at: number }>();
      return r.results ?? [];
    },
  };
}
