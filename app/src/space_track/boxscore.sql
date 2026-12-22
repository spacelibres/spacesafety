CREATE TABLE IF NOT EXISTS space_track_boxscore (
  country             TEXT PRIMARY KEY,
  spadoc_cd           TEXT,
  orbital_payload     INTEGER NOT NULL DEFAULT 0,
  orbital_rocket_body INTEGER NOT NULL DEFAULT 0,
  orbital_debris      INTEGER NOT NULL DEFAULT 0,
  orbital_total       INTEGER NOT NULL DEFAULT 0,
  decayed_payload     INTEGER NOT NULL DEFAULT 0,
  decayed_rocket_body INTEGER NOT NULL DEFAULT 0,
  decayed_debris      INTEGER NOT NULL DEFAULT 0,
  decayed_total       INTEGER NOT NULL DEFAULT 0,
  country_total       INTEGER NOT NULL DEFAULT 0
);
