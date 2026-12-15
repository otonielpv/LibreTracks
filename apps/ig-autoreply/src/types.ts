export interface Env {
  DB: D1Database;
  IG_APP_SECRET: string;
  IG_VERIFY_TOKEN: string;
  /** Token inicial; el vigente (renovado) vive en D1 (tabla kv). */
  IG_ACCESS_TOKEN: string;
  STATS_SECRET: string;
  IG_ACCOUNT_ID: string;
  GRAPH_VERSION?: string;
  GRAPH_HOST?: string;
}

export interface Store {
  /** true si el comentario es nuevo (lo reserva); false si ya estaba. */
  claimComment(commentId: string, now: number): Promise<boolean>;
  countOkSends(mediaId: string): Promise<number>;
  /** Estado de envío por comentario: ok, failed; los que no aparecen no tienen respuesta. */
  sendStatus(commentIds: string[]): Promise<Record<string, "ok" | "failed">>;
  releaseComment(commentId: string): Promise<void>;
  /** Fecha del primer envío del Worker (ms), o null. */
  firstSendAt(): Promise<number | null>;
  /** Borra el historial antiguo (envíos y comentarios ya procesados) para que la base no crezca sin límite. */
  prune(now: number): Promise<void>;
  getRule(mediaId: string): Promise<Rule | null>;
  listRules(): Promise<Rule[]>;
  upsertRule(rule: Rule, now: number): Promise<void>;
  deleteRule(mediaId: string): Promise<void>;
  recentSends(limit: number): Promise<{ comment_id: string; media_id: string; sent_at: number; ok: number; error: string | null; public_reply_ok: number | null }[]>;
  recordSend(r: { commentId: string; mediaId: string; now: number; ok: boolean; error?: string; publicReplyOk?: boolean | null }): Promise<void>;
  getKv(key: string): Promise<string | null>;
  setKv(key: string, value: string, now: number): Promise<void>;
  statsByMedia(): Promise<{ media_id: string; sent: number; clicks: number; failed: number; last_at: number }[]>;
}

export const DEFAULT_RULE_ID = "*";

export interface Rule {
  media_id: string;
  label: string | null;
  /** Palabras clave separadas por comas; null hereda. */
  keywords: string | null;
  /** 'button' = primer mensaje con botón y enlace al pulsarlo; 'direct' = todo en un mensaje. null hereda. */
  mode: "button" | "direct" | null;
  /** Mensaje único del modo directo. */
  dm_text: string | null;
  intro_text: string | null;
  button_text: string | null;
  link_text: string | null;
  link_button_text: string | null;
  link_url: string | null;
  /** null hereda; [] desactiva la respuesta pública. */
  public_replies: string[] | null;
  enabled: boolean;
}
