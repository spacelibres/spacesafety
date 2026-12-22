CREATE TABLE IF NOT EXISTS master_object (
  norad_id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  alias_names TEXT,
  cospar_id TEXT,
  object_class TEXT,
  satcat_type TEXT,
  owner TEXT,
  launch_date TEXT,
  decay_date TEXT,
  mass_kg REAL,
  cross_section_avg_m2 REAL,
  cross_section_max_m2 REAL,
  cross_section_min_m2 REAL,
  shape TEXT,
  status TEXT,
  maneuverable INTEGER NOT NULL DEFAULT 0,
  sources TEXT NOT NULL,
  source_count INTEGER NOT NULL DEFAULT 0,
  covariance_start TEXT,
  covariance_stop TEXT,
  /* Physical model. mass_kg and cross_section_avg_m2 above are the merged
     best values; these keep the parts that only one source provides. */
  hard_body_radius_m REAL,
  span_m REAL,
  diameter_m REAL,
  dry_mass_kg REAL,
  length_m REAL,
  ballistic_coefficient REAL,
  shape_number INTEGER,
  /* Launch record (McDowell): who built it and what bus it flies on. */
  manufacturer TEXT,
  bus TEXT,
  orbit_type TEXT,
  motor TEXT,
  /* Which source each contested value came from, as JSON: {"mass_kg":"discos",...}.
     A merged value without its provenance cannot be defended against an operator
     who says otherwise. */
  value_sources TEXT,
  merged_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS master_object_name_idx ON master_object(name);
CREATE INDEX IF NOT EXISTS master_object_class_idx ON master_object(object_class);
CREATE INDEX IF NOT EXISTS master_object_status_idx ON master_object(status);

-- L1: which source's element set is canonical for each object.
CREATE TABLE IF NOT EXISTS master_element_set (
  norad_id INTEGER PRIMARY KEY,
  source_id TEXT NOT NULL,
  trajectory_id TEXT NOT NULL,
  epoch TEXT,
  arc_hours REAL,
  sigma_km REAL,
  alternatives TEXT,
  selected_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS master_element_source_idx ON master_element_set(source_id);

-- L2: computed numbers. Never an input.
CREATE TABLE IF NOT EXISTS derived_state (
  norad_id INTEGER NOT NULL,
  kind TEXT NOT NULL,
  source_id TEXT,
  field TEXT NOT NULL,
  value_num REAL,
  value_text TEXT,
  unit TEXT,
  method TEXT NOT NULL,
  input_hash TEXT,
  computed_at TEXT NOT NULL,
  PRIMARY KEY (norad_id, kind, source_id, field)
);
CREATE INDEX IF NOT EXISTS derived_norad_idx ON derived_state(norad_id, kind);

-- L3: unresolved disagreements.
CREATE TABLE IF NOT EXISTS master_conflict (
  id TEXT PRIMARY KEY,
  norad_id INTEGER NOT NULL,
  field TEXT NOT NULL,
  claims_json TEXT NOT NULL,
  chosen_value TEXT,
  resolution TEXT NOT NULL,
  reason TEXT,
  detected_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS conflict_norad_idx ON master_conflict(norad_id);
CREATE INDEX IF NOT EXISTS conflict_field_idx ON master_conflict(field);

-- L0: every value every source gave, whether we chose it or not.
-- Unconditional, unlike master_conflict which records only disagreements we
-- happened to notice. This is what lets a merged value name its origin.
CREATE TABLE IF NOT EXISTS object_field_claim (
  norad_id INTEGER NOT NULL,
  field TEXT NOT NULL,
  source_id TEXT NOT NULL,
  value_num REAL,
  value_text TEXT,
  unit TEXT,
  source_field TEXT NOT NULL,
  observed_at TEXT NOT NULL,
  PRIMARY KEY (norad_id, field, source_id)
);
CREATE INDEX IF NOT EXISTS claim_field_source_idx ON object_field_claim(field, source_id);
CREATE INDEX IF NOT EXISTS claim_source_idx ON object_field_claim(source_id);
