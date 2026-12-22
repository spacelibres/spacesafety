INSERT INTO satcat(norad_id,name,object_type,owner,launch_date,decay_date,inclination,period,apogee,perigee,rcs_size,updated_at)
VALUES(5,'SAT NAME','PAYLOAD','US','2000-01-01','2020-02-01',51.6,93.0,420,400,'LARGE','t'),
(6,'DEBRIS','DEBRIS',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,'t');
INSERT INTO discos_objects(discos_id,norad_id,name,cospar_id,object_class,mass,x_sect_avg,pred_decay_date,updated_at)
VALUES('a',5,'ALT','2000-001A','Unknown',0,2.5,'2020-02-10','t'),('b',7,'ROCKET',NULL,'Rocket Body',99,NULL,NULL,'t');
INSERT INTO space_track_satcat(norad_id,sat_name,intl_des,object_type,country,launch,site,decay,inclination_deg,period_min,current,updated_at)
VALUES(5,'ST','2000-001B','PAYLOAD','US','2000-01-01','AF','2020-01-31',51.61,93.1,'N','t');
INSERT INTO object_physics(norad_id,adopted_mass_kg,hbr_mean_m,ballistic_coefficient,updated_at) VALUES(5,110,2,37,'t');
INSERT INTO object_launch_info(norad_id,manufacturer,dry_mass_kg,bus,updated_at) VALUES(5,'ABC',100,'B','t');
INSERT INTO objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,created_at,updated_at)
VALUES('five','op','FIVE',5,1,0,'t','t');
INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
VALUES('five-tle','five','op','catalog','tle','tle','2020-01-01T00:00:00Z','2020-01-01T00:00:00Z',1,'2020-01-01T00:00:00Z','t',1);
INSERT INTO object_sources(norad_id,source_id,epoch,inclination,mean_motion,eccentricity,fetched_at)
VALUES(5,'space-track','2020-01-01T00:00:00Z',52.2,15,0.001,'t'),(5,'tle','2020-01-01T00:00:00Z',52.2,15,0.001,'t');
