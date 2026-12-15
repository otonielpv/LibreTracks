-- Comentarios ya atendidos: Meta reintenta entregas, y solo se permite una
-- respuesta privada por comentario.
CREATE TABLE processed_comments (
  comment_id TEXT PRIMARY KEY,
  created_at INTEGER NOT NULL
);

-- Un registro por intento de envío.
CREATE TABLE sends (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  comment_id TEXT NOT NULL,
  media_id TEXT NOT NULL,
  sent_at INTEGER NOT NULL,
  ok INTEGER NOT NULL,
  error TEXT,
  public_reply_ok INTEGER
);
CREATE INDEX sends_media ON sends (media_id, ok);

-- Token de larga duración vigente y metadatos de su renovación.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
