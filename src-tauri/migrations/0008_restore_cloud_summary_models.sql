-- The multi-file import development branch also used schema version 5.
-- Restore the cloud table when upgrading a database from that branch.
CREATE TABLE IF NOT EXISTS cloud_summary_models (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  provider    TEXT NOT NULL CHECK (provider IN ('open_ai', 'anthropic')),
  endpoint    TEXT NOT NULL,
  model       TEXT NOT NULL,
  context     INTEGER NOT NULL,
  output      INTEGER NOT NULL,
  revision    TEXT NOT NULL
);
