PRAGMA journal_mode=WAL;
CREATE TABLE credentials(id TEXT PRIMARY KEY,operator_id TEXT NOT NULL,fingerprint TEXT NOT NULL,revoked_at TEXT,last_seen_at TEXT);
CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER);
CREATE TABLE pagination_tokens(token TEXT PRIMARY KEY,stream TEXT NOT NULL,cursor INTEGER NOT NULL,page_boundary TEXT,
filter_hash TEXT NOT NULL,created_at TEXT NOT NULL,last_used_at TEXT NOT NULL);
INSERT INTO operators(id,name,max_objects,created_at,updated_at) VALUES('owner','Fixture',8,'t','t');
INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','fixture',date('now','+2 days'),'t',2);
INSERT INTO earth_orientation SELECT julianday(date('now','+1 day'))-2400000.5,0,0,0,0,0,0,0,0,37;
INSERT INTO earth_orientation SELECT julianday(date('now','+2 days'))-2400000.5,0,0,0,0,0,0,0,0,37;
CREATE TABLE space_track_gp(norad_id INTEGER PRIMARY KEY,name TEXT,line1 TEXT,line2 TEXT);
INSERT INTO space_track_gp VALUES(25544,'ISS (ZARYA)',
'1 25544U 98067A   26299.59614366  .00006146  00000-0  11933-3 0  9995',
'2 25544  51.6336   9.8132 0006932 312.5452  47.4951 15.49065369592128');
