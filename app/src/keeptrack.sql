CREATE TABLE IF NOT EXISTS keeptrack_conjunction (
  id              INTEGER PRIMARY KEY,
  sat1_norad      INTEGER NOT NULL,
  sat1_name       TEXT,
  sat1_status     TEXT,
  sat2_norad      INTEGER NOT NULL,
  sat2_name       TEXT,
  sat2_status     TEXT,
  sat1_tle_age_d  REAL,
  sat2_tle_age_d  REAL,
  tca             TEXT,
  min_range_km    REAL,
  rel_speed_kms   REAL,
  max_prob        REAL,
  fetched_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ktc_tca_idx ON keeptrack_conjunction(tca);
CREATE INDEX IF NOT EXISTS ktc_sat1_idx ON keeptrack_conjunction(sat1_norad);
CREATE INDEX IF NOT EXISTS ktc_sat2_idx ON keeptrack_conjunction(sat2_norad);

CREATE TABLE IF NOT EXISTS keeptrack_reentry (
  norad_id        INTEGER PRIMARY KEY,
  name            TEXT,
  decay_epoch     TEXT,
  window_hours    REAL,
  msg_epoch       TEXT,
  lat             REAL,
  lon             REAL,
  inclination_deg REAL,
  direction       TEXT,
  high_interest   INTEGER NOT NULL DEFAULT 0,
  fetched_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ktr_decay_idx ON keeptrack_reentry(decay_epoch);

CREATE TABLE IF NOT EXISTS keeptrack_launch_stat (
  kind    TEXT NOT NULL,
  key1    TEXT NOT NULL,
  key2    TEXT,
  launches INTEGER NOT NULL,
  successes INTEGER,
  failures  INTEGER,
  fetched_at TEXT NOT NULL,
  PRIMARY KEY (kind, key1, key2)
);

CREATE TABLE IF NOT EXISTS keeptrack_upcoming_launch (
  id        TEXT PRIMARY KEY,
  name      TEXT,
  net       TEXT,
  status    TEXT,
  vehicle   TEXT,
  pad       TEXT,
  fetched_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS keeptrack_metrics (name TEXT PRIMARY KEY, value INTEGER NOT NULL, fetched_at TEXT NOT NULL);
