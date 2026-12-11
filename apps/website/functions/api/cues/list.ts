/// <reference types="@cloudflare/workers-types" />
import { json, LIMITS, preflight, type CuesEnv } from "./_common";

type Row = {
  id: string; name: string; description: string; author: string; license: string; tags: string;
  lang: string; format_version: number; cue_count: number; rule_count: number; bytes: number; created_at: number;
};

/** GET /api/cues/list?q=&tag=&lang=&page=0 : only published packs, newest first. */
export const onRequestGet: PagesFunction<CuesEnv> = async ({ request, env }) => {
  const url = new URL(request.url);
  const q = (url.searchParams.get("q") ?? "").trim().slice(0, 60).toLowerCase();
  const tag = (url.searchParams.get("tag") ?? "").trim().slice(0, 24).toLowerCase();
  const lang = (url.searchParams.get("lang") ?? "").trim().slice(0, 8);
  const page = Math.max(0, Math.min(1000, Number(url.searchParams.get("page")) || 0));
  const escape = (value: string) => value.replace(/[\\%_]/g, "\\$&");

  const where = ["status = 'published'"];
  const params: unknown[] = [];
  if (q) {
    params.push(`%${escape(q)}%`);
    where.push(`(lower(name) LIKE ?${params.length} ESCAPE '\\' OR lower(description) LIKE ?${params.length} ESCAPE '\\')`);
  }
  if (tag) {
    params.push(`%"${escape(tag)}"%`);
    where.push(`lower(tags) LIKE ?${params.length} ESCAPE '\\'`);
  }
  if (lang) {
    params.push(lang);
    where.push(`lang = ?${params.length}`);
  }
  params.push(LIMITS.pageSize + 1, page * LIMITS.pageSize);
  const result = await env.TELEMETRY_DB.prepare(
    `SELECT id, name, description, author, license, tags, lang, format_version, cue_count, rule_count, bytes, created_at
       FROM cue_packs WHERE ${where.join(" AND ")}
      ORDER BY created_at DESC LIMIT ?${params.length - 1} OFFSET ?${params.length}`,
  )
    .bind(...params)
    .all<Row>();
  const rows = result.results;
  return json(
    {
      packs: rows.slice(0, LIMITS.pageSize).map((row) => ({
        id: row.id,
        name: row.name,
        description: row.description,
        author: row.author,
        license: row.license,
        tags: JSON.parse(row.tags) as string[],
        lang: row.lang,
        formatVersion: row.format_version,
        cueCount: row.cue_count,
        ruleCount: row.rule_count,
        bytes: row.bytes,
        createdAt: row.created_at,
      })),
      hasMore: rows.length > LIMITS.pageSize,
    },
    200,
    { "Cache-Control": "public, max-age=60" },
  );
};

export const onRequestOptions: PagesFunction = async () => preflight();
