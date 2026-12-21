// Mirror only the queue tables in memory. Tests check the compatibility schema.
pub(super) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS stream_seq (
  name TEXT PRIMARY KEY,
  value INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS operators (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT,
  phone TEXT,
  max_objects INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS objects (
  id TEXT PRIMARY KEY,
  operator_id TEXT NOT NULL,
  object_name TEXT NOT NULL,
  norad_id INTEGER,
  hard_body_radius REAL NOT NULL,
  maneuverability INTEGER NOT NULL,
  alive INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS trajectories (
  id TEXT PRIMARY KEY,
  object_id TEXT NOT NULL,
  operator_id TEXT NOT NULL,
  upload_type TEXT NOT NULL,
  state_source TEXT NOT NULL,
  screened_status TEXT NOT NULL DEFAULT 'not_screened',
  file_format TEXT NOT NULL,
  start_at TEXT,
  end_at TEXT,
  point_count INTEGER NOT NULL DEFAULT 0,
  screened_at TEXT,
  uploaded_at TEXT NOT NULL,
  created_at TEXT NOT NULL,
  auto_relinquish_pc_threshold REAL,
  seq INTEGER NOT NULL,
  has_covariance INTEGER NOT NULL DEFAULT 0,
  companion_id TEXT
);
CREATE TABLE IF NOT EXISTS events (
  id TEXT PRIMARY KEY,
  object1_id TEXT NOT NULL,
  object1_name TEXT NOT NULL,
  object1_maneuverable INTEGER NOT NULL,
  operator1_id TEXT NOT NULL,
  operator1_name TEXT NOT NULL,
  object2_id TEXT NOT NULL,
  object2_name TEXT NOT NULL,
  object2_maneuverable INTEGER NOT NULL,
  operator2_id TEXT NOT NULL,
  operator2_name TEXT NOT NULL,
  claim_status_operator1 TEXT NOT NULL DEFAULT 'none',
  claim_status_operator2 TEXT NOT NULL DEFAULT 'none',
  last_status_update_operator1 TEXT,
  last_status_update_operator2 TEXT,
  first_cdm_tca_gps_nanos TEXT,
  creation_time TEXT NOT NULL,
  updated_time TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cdms (
  id TEXT PRIMARY KEY,
  event_id TEXT,
  created_at TEXT NOT NULL,
  is_active INTEGER NOT NULL DEFAULT 1,
  trajectory1_id TEXT NOT NULL,
  trajectory1_source TEXT NOT NULL,
  trajectory1_created_at TEXT,
  object1_id TEXT NOT NULL,
  object1_name TEXT NOT NULL,
  object1_maneuverable INTEGER,
  operator1_id TEXT NOT NULL,
  operator1_name TEXT NOT NULL,
  trajectory2_id TEXT NOT NULL,
  trajectory2_source TEXT NOT NULL,
  trajectory2_created_at TEXT,
  object2_id TEXT NOT NULL,
  object2_name TEXT NOT NULL,
  object2_maneuverable INTEGER,
  operator2_id TEXT NOT NULL,
  operator2_name TEXT NOT NULL,
  probability_of_collision REAL,
  tca_gps_nanos TEXT NOT NULL,
  miss_distance_km REAL,
  total_miss_distance_km REAL,
  relative_speed_km_s REAL,
  rtn_r REAL,
  rtn_t REAL,
  rtn_n REAL,
  cov_xx REAL,
  cov_xy REAL,
  cov_yy REAL,
  file_json TEXT NOT NULL,
  is_hypothetical INTEGER NOT NULL DEFAULT 0,
  seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS catalog (
  object_id TEXT NOT NULL,
  state_source TEXT NOT NULL,
  trajectory_id TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (object_id, state_source)
);
CREATE TABLE IF NOT EXISTS screening_jobs (
  id TEXT PRIMARY KEY,
  trajectory_id TEXT NOT NULL,
  against_trajectory_id TEXT,
  status TEXT NOT NULL DEFAULT 'pending',
  attempts INTEGER NOT NULL DEFAULT 0,
  worker_id TEXT,
  dispatched_at TEXT,
  completed_at TEXT,
  last_error TEXT,
  created_at TEXT NOT NULL,
  seq INTEGER NOT NULL
);";
