-- How each operation of the app ends and, when it fails, a classified reason
-- (docs/TELEMETRY.md, "Operation outcomes"). Apply before deploying the
-- website and before releasing the app that sends consent version 4.
--
-- The vocabulary (operations, codes, traits) is checked by the API and not
-- here: adding a code must not need a table rebuild.
CREATE TABLE IF NOT EXISTS telemetry_operation_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  received_at INTEGER NOT NULL,
  utc_day TEXT NOT NULL,
  daily_device_token TEXT NOT NULL CHECK (length(daily_device_token) = 64),
  app_version TEXT NOT NULL,
  os TEXT NOT NULL,
  arch TEXT NOT NULL,
  device_class TEXT NOT NULL,
  country_code TEXT NOT NULL DEFAULT 'XX' CHECK (length(country_code) = 2),
  operation TEXT NOT NULL CHECK (length(operation) <= 40),
  outcome TEXT NOT NULL CHECK (outcome IN ('success', 'error', 'cancelled', 'degraded')),
  source TEXT NOT NULL CHECK (length(source) <= 20),
  -- Name of LibreTracks' own command, only on failures.
  command TEXT NOT NULL DEFAULT '' CHECK (length(command) <= 64),
  code TEXT NOT NULL DEFAULT '' CHECK (length(code) <= 40),
  os_code INTEGER,
  -- Words of a closed vocabulary; never the message.
  hint TEXT NOT NULL DEFAULT '' CHECK (length(hint) <= 200),
  -- file:line of LibreTracks' own code.
  site TEXT NOT NULL DEFAULT '' CHECK (length(site) <= 80),
  -- Yes/no facts about the paths involved, comma separated; '' without a path.
  path_traits TEXT NOT NULL DEFAULT '' CHECK (length(path_traits) <= 200),
  extension TEXT NOT NULL DEFAULT '' CHECK (length(extension) <= 10),
  count INTEGER NOT NULL CHECK (count BETWEEN 1 AND 10000)
);

CREATE INDEX IF NOT EXISTS telemetry_operation_received_at
  ON telemetry_operation_events(received_at);

CREATE INDEX IF NOT EXISTS telemetry_operation_daily_token
  ON telemetry_operation_events(daily_device_token, received_at);
