CREATE TABLE environment_snapshot(source,last_observed);
 INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');
 CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
 INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);
 CREATE TABLE space_track_gp(norad_id INTEGER PRIMARY KEY,name TEXT NOT NULL,epoch TEXT NOT NULL,line1 TEXT NOT NULL,line2 TEXT NOT NULL,updated_at TEXT NOT NULL);
 INSERT INTO space_track_gp VALUES(5,'AUTH-ONLY','2025-01-01T18:50:19Z','1 00005U 58002B   25001.78495062  .00000023  00000-0  28098-4 0  4754','2 00005  34.2682 348.7242 0009667 331.7664  19.3264 15.82419157413668','2025-01-02T01:00:00Z');
 INSERT INTO space_track_satcat(norad_id,sat_name,site,perigee_km,apogee_km,updated_at) VALUES(5,'AUTH-ONLY','X',350,390,'2025-01-02T01:00:00Z'),(42,'AUTH-ALT','X',700,750,'2025-01-02T01:00:00Z');
 INSERT INTO launch_site VALUES('X','AUTH-SITE');
