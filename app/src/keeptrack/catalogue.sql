CREATE TABLE IF NOT EXISTS keeptrack_object (
  norad_id       INTEGER,
  cospar_id      TEXT,
  name           TEXT,
  alt_name       TEXT,
  kt_type        INTEGER,
  launch_date    TEXT,
  country        TEXT,
  owner          TEXT,
  launch_site    TEXT,
  launch_vehicle TEXT,
  manufacturer   TEXT,
  bus            TEXT,
  configuration  TEXT,
  shape          TEXT,
  launch_mass_kg REAL,
  dry_mass_kg    REAL,
  length_m       REAL,
  diameter_m     REAL,
  span_m         REAL,
  motor          TEXT,
  rcs_m2         REAL,
  purpose        TEXT,
  source         TEXT,
  source_urls    TEXT,
  tle_epoch      TEXT,
  fetched_at     TEXT NOT NULL,
  PRIMARY KEY (norad_id, cospar_id)
);
CREATE INDEX IF NOT EXISTS kt_manufacturer_idx ON keeptrack_object(manufacturer);
CREATE INDEX IF NOT EXISTS kt_shape_idx ON keeptrack_object(shape);
CREATE INDEX IF NOT EXISTS kt_cospar_idx ON keeptrack_object(cospar_id);
