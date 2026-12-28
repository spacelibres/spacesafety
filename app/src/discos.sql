CREATE TABLE IF NOT EXISTS discos_objects (
  discos_id TEXT PRIMARY KEY,
  norad_id INTEGER,
  cospar_id TEXT,
  name TEXT,
  object_class TEXT,
  mission TEXT,
  mass REAL,
  shape TEXT,
  width REAL,
  height REAL,
  depth REAL,
  diameter REAL,
  span REAL,
  x_sect_max REAL,
  x_sect_min REAL,
  x_sect_avg REAL,
  first_epoch TEXT,
  pred_decay_date TEXT,
  active INTEGER,
  catalogued_fragments INTEGER,
  on_orbit_catalogued_fragments INTEGER,
  vimpel_id INTEGER,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS discos_objects_norad_idx ON discos_objects(norad_id);
CREATE INDEX IF NOT EXISTS discos_objects_name_idx ON discos_objects(name);
CREATE TABLE IF NOT EXISTS discos_fragmentation (
      discos_id        TEXT PRIMARY KEY,
      epoch            TEXT,
      event_type       TEXT,
      latitude_deg     REAL,
      longitude_deg    REAL,
      altitude_km      REAL,
      comment          TEXT,
      objects_url      TEXT,
      member_count     INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS dsfrag_epoch_idx ON discos_fragmentation(epoch);
    CREATE INDEX IF NOT EXISTS dsfrag_type_idx  ON discos_fragmentation(event_type);
