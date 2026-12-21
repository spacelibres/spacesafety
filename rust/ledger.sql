CREATE TABLE IF NOT EXISTS data_sources (
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  kind TEXT NOT NULL,
  format TEXT NOT NULL,
  credential_env TEXT,
  refresh_minutes INTEGER NOT NULL DEFAULT 120,
  enabled INTEGER NOT NULL DEFAULT 1,
  notes TEXT,
  last_success_at TEXT,
  last_attempt_at TEXT,
  last_error TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS source_fetches (
  id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL,
  started_at TEXT NOT NULL,
  finished_at TEXT,
  -- 'ok' (downloaded) | 'unchanged' (304 or identical hash) | 'failed' | 'running'
  status TEXT NOT NULL DEFAULT 'running',
  bytes INTEGER,
  records INTEGER,
  path TEXT,
  sha256 TEXT,
  error TEXT,
  seq INTEGER NOT NULL,
  -- Conditional-request validators, so the next poll can ask "has this changed?"
  -- instead of transferring the body again.
  etag TEXT,
  last_modified TEXT
);
CREATE INDEX IF NOT EXISTS source_fetches_source_idx ON source_fetches(source_id, started_at);
CREATE INDEX IF NOT EXISTS source_fetches_seq_idx ON source_fetches(seq);
