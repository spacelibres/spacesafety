CREATE TABLE IF NOT EXISTS space_track_cdm_public (
      cdm_id            TEXT PRIMARY KEY,
      created           TEXT,
      tca               TEXT NOT NULL,
      min_range_km      REAL,
      pc                REAL,
      emergency         INTEGER NOT NULL DEFAULT 0,
      sat1_norad        INTEGER,
      sat1_name         TEXT,
      sat1_object_type  TEXT,
      sat1_rcs          TEXT,
      sat1_excl_vol_km  REAL,
      sat2_norad        INTEGER,
      sat2_name         TEXT,
      sat2_object_type  TEXT,
      sat2_rcs          TEXT,
      sat2_excl_vol_km  REAL
    );
    CREATE INDEX IF NOT EXISTS stcdm_tca_idx  ON space_track_cdm_public(tca);
    CREATE INDEX IF NOT EXISTS stcdm_pc_idx   ON space_track_cdm_public(pc);
    CREATE INDEX IF NOT EXISTS stcdm_sat1_idx ON space_track_cdm_public(sat1_norad);
    CREATE INDEX IF NOT EXISTS stcdm_sat2_idx ON space_track_cdm_public(sat2_norad);
