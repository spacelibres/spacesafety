CREATE TABLE IF NOT EXISTS ct_supgp (
  feed TEXT NOT NULL, norad INTEGER NOT NULL, intl TEXT NOT NULL, epoch TEXT NOT NULL,
  motion REAL NOT NULL, eccentricity REAL NOT NULL, inclination REAL NOT NULL, raan REAL NOT NULL,
  argp REAL NOT NULL, anomaly REAL NOT NULL, ephemeris INTEGER NOT NULL, bstar REAL NOT NULL, rms REAL,
  PRIMARY KEY(feed,norad,epoch)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS public_sync (
  feed TEXT PRIMARY KEY, checked INTEGER NOT NULL, received INTEGER,
  rows INTEGER, modified TEXT, error TEXT);
CREATE TABLE IF NOT EXISTS ct_satcat (
  norad INTEGER PRIMARY KEY, name TEXT NOT NULL, intl TEXT, kind TEXT, status TEXT, owner TEXT,
  launch TEXT, site TEXT, decay TEXT, period REAL, inclination REAL, apogee REAL, perigee REAL,
  rcs REAL, data_status TEXT, center TEXT, orbit_type TEXT);
CREATE TABLE IF NOT EXISTS ct_gp (
  norad INTEGER PRIMARY KEY, name TEXT NOT NULL, intl TEXT, epoch TEXT NOT NULL,
  motion REAL, eccentricity REAL, inclination REAL, raan REAL, argp REAL, anomaly REAL,
  ephemeris INTEGER, classification TEXT, element INTEGER, revolution INTEGER,
  bstar REAL, dot REAL, ddot REAL);
CREATE TABLE IF NOT EXISTS sl_index (norad INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE VIEW IF NOT EXISTS public_index AS
  SELECT norad,name FROM ct_satcat
  UNION ALL SELECT norad,name FROM ct_gp WHERE norad NOT IN (SELECT norad FROM ct_satcat)
  UNION ALL SELECT norad,name FROM sl_index WHERE norad NOT IN (SELECT norad FROM ct_satcat)
    AND norad NOT IN (SELECT norad FROM ct_gp);

CREATE TABLE IF NOT EXISTS socrates_event (
  norad1        INTEGER NOT NULL,
  norad2        INTEGER NOT NULL,
  name1         TEXT NOT NULL,
  name2         TEXT NOT NULL,
  age1_d        REAL,
  age2_d        REAL,
  tca           TEXT,
  min_range_km  REAL,
  rel_speed_kms REAL,
  max_prob      REAL,
  dilution      REAL,
  fetched_at    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS socrates_tca_idx ON socrates_event(tca);
CREATE INDEX IF NOT EXISTS socrates_range_idx ON socrates_event(min_range_km);
CREATE INDEX IF NOT EXISTS socrates_prob_idx ON socrates_event(max_prob);
CREATE INDEX IF NOT EXISTS socrates_norad1_idx ON socrates_event(norad1);
CREATE INDEX IF NOT EXISTS socrates_norad2_idx ON socrates_event(norad2);

CREATE TABLE IF NOT EXISTS socrates_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS observation_feed (
  source TEXT PRIMARY KEY,
  checked_at INTEGER NOT NULL,
  received_at INTEGER,
  payload TEXT
);

CREATE TABLE IF NOT EXISTS public_checkpoint (feed TEXT PRIMARY KEY, received INTEGER NOT NULL, sha256 TEXT NOT NULL);
