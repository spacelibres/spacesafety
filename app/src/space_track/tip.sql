CREATE TABLE IF NOT EXISTS space_track_tip (
  norad_id       INTEGER NOT NULL,
  msg_epoch      TEXT NOT NULL,
  decay_epoch    TEXT NOT NULL,
  window_min     REAL,
  rev            INTEGER,
  direction      TEXT,
  lat_deg        REAL,
  lon_deg        REAL,
  incl_deg       REAL,
  high_interest  INTEGER NOT NULL DEFAULT 0,
  tip_id         TEXT,
  PRIMARY KEY (norad_id, msg_epoch, decay_epoch)
);
CREATE INDEX IF NOT EXISTS sttip_decay_idx ON space_track_tip(decay_epoch);
CREATE INDEX IF NOT EXISTS sttip_msg_idx   ON space_track_tip(msg_epoch);
