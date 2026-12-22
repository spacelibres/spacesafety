CREATE TABLE IF NOT EXISTS object_classification (
  norad_id INTEGER PRIMARY KEY, country TEXT, constellation TEXT, operator TEXT,
  purpose TEXT, purpose_group TEXT, regime TEXT NOT NULL, regime_basis TEXT NOT NULL,
  bus TEXT, object_class TEXT NOT NULL DEFAULT 'UNKNOWN', class_detail TEXT,
  class_source TEXT, computed_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS cls_country_idx ON object_classification(country);
CREATE INDEX IF NOT EXISTS cls_constellation_idx ON object_classification(constellation);
CREATE INDEX IF NOT EXISTS cls_regime_idx ON object_classification(regime);
CREATE INDEX IF NOT EXISTS cls_purpose_idx ON object_classification(purpose_group);
CREATE INDEX IF NOT EXISTS cls_class_idx ON object_classification(object_class);
