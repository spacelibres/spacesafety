CREATE TABLE IF NOT EXISTS space_weather (
 day TEXT PRIMARY KEY, bsrn INTEGER, nd INTEGER, kp_sum INTEGER, ap_avg INTEGER,
 cp REAL, c9 INTEGER, isn INTEGER, f107_obs REAL, f107_ctr81 REAL,
 f107_adj_ctr81 REAL, kp_json TEXT
);
CREATE TABLE IF NOT EXISTS earth_orientation (
 mjd INTEGER PRIMARY KEY, x_arcsec REAL, y_arcsec REAL, ut1_utc_s REAL, lod_s REAL,
 dpsi_arcsec REAL, deps_arcsec REAL, dx_arcsec REAL, dy_arcsec REAL, dat_s INTEGER
);
CREATE TABLE IF NOT EXISTS environment_driver (
 day TEXT PRIMARY KEY, ap_json TEXT NOT NULL, adjusted_sfu REAL,
 trailing81_sfu REAL, adjusted_trailing81_sfu REAL,
 flux_quality TEXT NOT NULL CHECK(flux_quality = 'OBS')
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS environment_snapshot (
 source TEXT PRIMARY KEY, sha256 TEXT NOT NULL, last_observed TEXT NOT NULL,
 imported_utc TEXT NOT NULL, observations INTEGER NOT NULL
) WITHOUT ROWID;
