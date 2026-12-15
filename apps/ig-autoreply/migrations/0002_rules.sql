-- Reglas editables desde /admin. media_id '*' es la regla por defecto.
CREATE TABLE rules (
  media_id TEXT PRIMARY KEY,
  label TEXT,
  keywords TEXT,          -- separadas por comas; NULL = usar la de '*' o «link»
  dm_text TEXT,           -- NULL = usar la de '*' o el texto integrado
  public_replies TEXT,    -- JSON array; NULL = heredar; [] = no responder en público
  enabled INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL
);
