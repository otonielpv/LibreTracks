-- Community cue library (functions/api/cues/). Packs are .ltcues files: no
-- audio, no paths, no session ids. Metadata lives here, the file in R2 under
-- `r2_key` (binding CUES_BUCKET).

CREATE TABLE cue_packs (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  author TEXT NOT NULL,
  license TEXT NOT NULL CHECK (license IN ('CC0', 'CC-BY-4.0')),
  tags TEXT NOT NULL DEFAULT '[]',
  lang TEXT NOT NULL DEFAULT '',
  format_version INTEGER NOT NULL,
  cue_count INTEGER NOT NULL,
  rule_count INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  r2_key TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('published', 'pending', 'suspended', 'removed')),
  created_at INTEGER NOT NULL,
  reports INTEGER NOT NULL DEFAULT 0,
  uploader_hash TEXT NOT NULL
);
CREATE INDEX cue_packs_status_created ON cue_packs (status, created_at DESC);

-- One row per installation that reported a pack: the unique key makes the same
-- installation count once however many times it reports.
CREATE TABLE cue_reports (
  pack_id TEXT NOT NULL,
  reporter_hash TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (pack_id, reporter_hash)
);

-- Daily counters per anonymous installation hash and kind ('upload', 'report').
CREATE TABLE cue_limits (
  day TEXT NOT NULL,
  actor_hash TEXT NOT NULL,
  kind TEXT NOT NULL,
  count INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (day, actor_hash, kind)
);

-- Server switches: 'prequeue' = 'on' holds new uploads as pending until approved.
CREATE TABLE cue_settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
