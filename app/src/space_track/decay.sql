CREATE TABLE IF NOT EXISTS space_track_decay (
  norad_id     INTEGER NOT NULL,
  msg_epoch    TEXT NOT NULL,
  decay_epoch  TEXT NOT NULL,
  name         TEXT,
  intldes      TEXT,
  country      TEXT,
  rcs_size     TEXT,
  source       TEXT,
  msg_type     TEXT,
  PRIMARY KEY (norad_id, msg_epoch)
);
CREATE INDEX IF NOT EXISTS stdecay_epoch_idx ON space_track_decay(decay_epoch);
CREATE INDEX IF NOT EXISTS stdecay_intl_idx  ON space_track_decay(intldes);
