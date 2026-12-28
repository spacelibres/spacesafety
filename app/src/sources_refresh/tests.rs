use super::*;
const ENTITY: &str = "1 00005U 58002B   26361.50755920  .00000285  00000-0  33973-3 0  9994";
const SECOND: &str = "2 00005  34.2592  77.5758 1840912 290.2752  50.9884 10.86122842464308";
const XP: &str = "1 00005U 58002B   26361.23922388 +.00000000 -17124-1  11816 0 4 00016";
const SECOND_XP: &str = "2 00005  34.2562  78.4009 1835409 289.1086  81.7478 10.85587406000000";

#[test]
fn options() {
    let parse =
        |s: &str| Command::parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
    for bad in [
        "",
        "--only spacebook-xp-tle",
        "--no-download",
        "--no-download --only starlink-ocm",
        "--no-download --only spacebook-xp-tle,spacebook-xp-tle",
        "--no-download --only spacebook-xp-tle --max-age 0",
        "--no-download --only spacebook-xp-tle --force",
    ] {
        assert!(parse(bad).is_err());
    }
    assert!(
        !parse("--no-download --only spacebook-entity-tle")
            .unwrap()
            .apply
    );
}

fn sample(split: bool) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(crate::screening_schema::SCHEMA)?;
    db.execute_batch("CREATE TABLE object_sources(norad_id INTEGER,source_id TEXT,epoch TEXT,inclination REAL,raan REAL,eccentricity REAL,arg_perigee REAL,mean_anomaly REAL,mean_motion REAL,bstar REAL,pos_x REAL,pos_y REAL,pos_z REAL,delta_km REAL,fetched_at TEXT,PRIMARY KEY(norad_id,source_id));
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
        CREATE TABLE sb_catalogue(norad INTEGER,intl TEXT,decay TEXT);
        INSERT INTO sb_catalogue VALUES(5,'1958-002B',NULL);
        CREATE TABLE space_track_satcat(norad_id INTEGER,intl_des TEXT,decay TEXT,sat_name TEXT,rcs_size TEXT,object_type TEXT);
        INSERT INTO space_track_satcat VALUES(5,'1958-002B',NULL,'TEST','SMALL','PAYLOAD');")?;
    if split {
        db.execute_batch("ATTACH DATABASE ':memory:' AS orbits;CREATE TABLE orbits.trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL)")?;
    }
    Ok(db)
}
fn batch(db: &mut Connection, split: bool, apply: bool) -> Result<(usize, i64, Reports)> {
    let now = "2026-12-28T00:00:00Z".parse()?;
    let tx = db.transaction()?;
    init(&tx)?;
    let mut reports = Reports::new();
    for (feed, a, b) in [(Extra::Tle, ENTITY, SECOND), (Extra::Xp, XP, SECOND_XP)] {
        let mut input = Input::new(&tx, feed, now, 30, now)?;
        input.add(a, b, spacesafety_gp::tle::inspect(a, b).unwrap())?;
        reports.insert(feed.id(), input.report(1, "test"));
    }
    identities(&tx)?;
    let objects = publish::plan(&tx, split, &mut reports)?;
    let written = publish::save(&tx, split, apply, now)?;
    for r in reports.values() {
        r.validate()?;
    }
    tx.commit()?;
    Ok((objects, written, reports))
}
fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn replay_and_rollback() -> Result<()> {
    for split in [false, true] {
        let mut db = sample(split)?;
        let files = if split {
            "orbits.trajectory_files"
        } else {
            "main.trajectory_files"
        };
        let (objects, writes, _) = batch(&mut db, split, false)?;
        assert_eq!((objects, writes), (1, 2));
        db.execute_batch("CREATE TRIGGER stop BEFORE INSERT ON object_sources WHEN NEW.source_id='spacebook-xp-tle' BEGIN SELECT raise(ABORT,'abort last source'); END")?;
        assert!(batch(&mut db, split, true).is_err());
        for table in [
            files,
            "objects",
            "catalog",
            "trajectories",
            "object_sources",
            "stream_seq",
        ] {
            assert_eq!(scalar(&db, &format!("SELECT count(*) FROM {table}")), 0);
        }
        db.execute_batch("DROP TRIGGER stop")?;
        let (objects, writes, _) = batch(&mut db, split, true)?;
        assert_eq!((objects, writes), (1, 2));
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM object_sources WHERE (bstar IS NULL)=(source_id='spacebook-xp-tle')"
            ),
            2
        );
        assert_eq!(scalar(&db, &format!("SELECT count(*) FROM {files}")), 2);
        if split {
            assert_eq!(scalar(&db, "SELECT count(*) FROM main.trajectory_files"), 0)
        }
        assert_eq!(batch(&mut db, split, true)?.1, 0);
        assert_eq!(scalar(&db, "SELECT value FROM stream_seq"), 2);
        db.execute_batch("UPDATE object_sources SET epoch='2027-01-01T00:00:00Z' WHERE source_id='spacebook-xp-tle';
            UPDATE trajectories SET start_at='2020-01-01T00:00:00Z',screened_status='screened',screened_at='prior' WHERE state_source='spacebook-entity-tle';")?;
        let (_, writes, results) = batch(&mut db, split, true)?;
        assert_eq!(writes, 1);
        assert_eq!(results[Extra::Xp.id()].decisions.older, 1);
        assert_eq!(results[Extra::Tle.id()].decisions.updated, 1);
        assert_eq!(
            scalar(
                &db,
                "SELECT count(*) FROM trajectories WHERE screened_status='not_screened' AND screened_at IS NULL"
            ),
            2
        );
        assert_eq!(scalar(&db, "SELECT count(*) FROM catalog"), 2);
        assert_eq!(scalar(&db, "SELECT value FROM stream_seq"), 3);
    }
    Ok(())
}

#[test]
fn owners_and_other_sources() -> Result<()> {
    let mut db = sample(false)?;
    db.execute_batch("INSERT INTO objects VALUES('private','owner','original',5,12,0,1,'then','then');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq) VALUES
        ('a','private','owner','candidate','spacebook-xp-tle','tle','then','then',91),
        ('b','private','owner','definitive','operator_ephemeris','itc','then','then',92);
        INSERT INTO catalog VALUES('private','operator_ephemeris','b','then');
        INSERT INTO trajectory_files VALUES('a','candidate'),('b','untouched');")?;
    let (new, writes, _) = batch(&mut db, false, true)?;
    assert_eq!((new, writes), (0, 2));
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM trajectories WHERE operator_id='owner'"
        ),
        4
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM objects WHERE object_name='original' AND hard_body_radius=12"
        ),
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM trajectory_files WHERE file_text IN ('candidate','untouched')"
        ),
        2
    );
    assert_eq!(scalar(&db, "SELECT value FROM stream_seq"), 94);
    db.execute_batch("UPDATE catalog SET trajectory_id='a' WHERE state_source='spacebook-xp-tle';UPDATE trajectories SET operator_id='other' WHERE state_source='spacebook-entity-tle'")?;
    let (_, writes, results) = batch(&mut db, false, true)?;
    assert_eq!(writes, 0);
    assert!(results.values().all(|r| r.decisions.conflict == 1));
    db.execute_batch("INSERT INTO objects VALUES('other','b','dup',5,1,0,1,'now','now')")?;
    let (_, writes, results) = batch(&mut db, false, true)?;
    assert_eq!(writes, 0);
    assert!(results.values().all(|r| r.decisions.ambiguous == 1));
    Ok(())
}

#[test]
fn time_and_identity_filters() -> Result<()> {
    let mut db = sample(false)?;
    init(&db)?;
    let r = spacesafety_gp::tle::inspect(ENTITY, SECOND).unwrap();
    for days in [-1, 31] {
        let now = r.epoch + Duration::days(days);
        let mut input = Input::new(&db, Extra::Tle, now, 30, now)?;
        input.add(
            ENTITY,
            SECOND,
            spacesafety_gp::tle::inspect(ENTITY, SECOND).unwrap(),
        )?;
        assert_eq!(
            (input.future, input.stale),
            if days < 0 { (1, 0) } else { (0, 1) }
        );
    }
    db.execute_batch("UPDATE sb_catalogue SET intl='1958-002A';UPDATE space_track_satcat SET intl_des='1958-002A'")?;
    let (_, writes, results) = batch(&mut db, false, true)?;
    assert_eq!(writes, 0);
    assert!(results.values().all(|r| r.decisions.conflict == 1));
    Ok(())
}
