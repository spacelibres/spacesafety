CREATE TABLE IF NOT EXISTS sb_reference (
  name TEXT,
  cospar_id TEXT,
  norad_id INTEGER PRIMARY KEY CHECK(norad_id BETWEEN 1 AND 999999999),
  object_type TEXT,
  ops_status_code TEXT,
  owner TEXT,
  launch_date TEXT,
  launch_site TEXT,
  decay_date TEXT,
  period_min TEXT,
  inclination_deg TEXT,
  apogee_km TEXT,
  perigee_km TEXT,
  orbit_center TEXT,
  orbit_type TEXT,
  comspoc_id TEXT UNIQUE NOT NULL,
  rcs_size TEXT,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sb_status (
  spacebook_id TEXT PRIMARY KEY NOT NULL,
  spacebook_status TEXT,
  object_type TEXT,
  ops_status_code TEXT,
  has_covariance_plot INTEGER CHECK(has_covariance_plot IN (0,1)),
  has_sp_covariance_plot INTEGER CHECK(has_sp_covariance_plot IN (0,1)),
  covariance_start TEXT,
  covariance_stop TEXT,
  reference_ephemeris_start TEXT,
  reference_ephemeris_stop TEXT,
  updated_at TEXT NOT NULL
);
