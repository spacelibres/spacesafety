CREATE TABLE IF NOT EXISTS space_track_satcat (
  norad_id INTEGER PRIMARY KEY,
  intl_des TEXT,
  object_type TEXT,
  sat_name TEXT,
  country TEXT,
  launch TEXT,
  site TEXT,
  decay TEXT,
  period_min REAL,
  inclination_deg REAL,
  apogee_km REAL,
  perigee_km REAL,
  rcs_value REAL,
  rcs_size TEXT,
  current TEXT,
  comment TEXT,
  comment_code TEXT,
  file_ref TEXT,
  launch_year INTEGER,
  launch_num INTEGER,
  launch_piece TEXT,
  object_name TEXT,
  object_id TEXT,
  object_number TEXT,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS st_satcat_country_idx ON space_track_satcat(country);
CREATE INDEX IF NOT EXISTS st_satcat_type_idx ON space_track_satcat(object_type);
CREATE INDEX IF NOT EXISTS st_satcat_intl_idx ON space_track_satcat(intl_des) WHERE intl_des IS NOT NULL;
