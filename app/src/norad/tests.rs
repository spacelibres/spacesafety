use super::*;
const NOW: i64 = 1_735_689_600_000;
fn fixture() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../space_track/satcat.sql"))?;
    db.execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY,object_name TEXT,operator_id TEXT,norad_id INTEGER,alive INTEGER,updated_at TEXT);
    CREATE TABLE trajectories(id TEXT PRIMARY KEY,object_id TEXT,operator_id TEXT,state_source TEXT,file_format TEXT,point_count INTEGER,start_at TEXT,end_at TEXT,companion_id TEXT,uploaded_at TEXT);
    CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
    INSERT INTO objects VALUES('a','demo','op',NULL,1,NULL),('b','other','op',NULL,1,NULL),('c','manual','op',99,1,NULL),('d','dead','op',NULL,0,NULL);
    INSERT INTO trajectories SELECT id,id,'op','operator','oem',6,'2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',NULL,'2025-01-01T00:00:00Z' FROM objects;
    INSERT INTO space_track_satcat(norad_id,sat_name,inclination_deg,apogee_km,perigee_km,updated_at) VALUES(10,'DEMO',90,530,510,'2025-01-01T00:00:00Z'),(11,'other',90,530,510,'2025-01-01T00:00:00Z');")?;
    db.execute(
        "INSERT INTO trajectory_files SELECT id,? FROM trajectories",
        [feeds::tests::fixture("oem")],
    )?;
    Ok(db)
}
#[test]
fn preview_apply_rollback_and_manual_ids() -> Result<()> {
    let mut db = fixture()?;
    let before = db.total_changes();
    let preview = execute(&mut db, false, NOW)?;
    assert_eq!(preview["resolved"], 2, "{preview}");
    assert_eq!(preview["updated"], 0);
    assert_eq!(before, db.total_changes());
    db.execute_batch("CREATE TRIGGER stop BEFORE UPDATE ON objects WHEN NEW.id='b' BEGIN SELECT RAISE(ABORT,'test'); END;")?;
    assert!(execute(&mut db, true, NOW).is_err());
    assert_eq!(execute(&mut db, false, NOW)?["resolved"], 2);
    db.execute_batch("DROP TRIGGER stop")?;
    assert_eq!(execute(&mut db, true, NOW)?["updated"], 2);
    assert_eq!(execute(&mut db, true, NOW)?["checked"], 0);
    assert_eq!(
        db.query_row("SELECT norad_id FROM objects WHERE id='c'", [], |r| r
            .get::<_, i64>(0))?,
        99
    );
    Ok(())
}
#[test]
fn reject_conflicts_and_expired_inputs() -> Result<()> {
    for (sql, why) in [
        (
            "UPDATE objects SET object_name='demo' WHERE id='b'",
            "multiple_objects",
        ),
        (
            "UPDATE objects SET norad_id=10 WHERE id='c'",
            "already_assigned",
        ),
        (
            "UPDATE trajectories SET operator_id='elsewhere'",
            "invalid_metadata",
        ),
        (
            "UPDATE trajectories SET state_source='spacex_optical'",
            "invalid_trajectory",
        ),
        (
            "UPDATE space_track_satcat SET decay='2024-01-01'",
            "no_orbit_match",
        ),
        (
            "UPDATE space_track_satcat SET updated_at='2024-12-01T00:00:00Z'",
            "stale_catalogue",
        ),
        ("UPDATE space_track_satcat SET sat_name='demo'", "ambiguous"),
        (
            "CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);INSERT INTO itc_origins VALUES('old',12);INSERT INTO trajectories SELECT 'old',object_id,operator_id,state_source,file_format,point_count,start_at,end_at,NULL,'2024-01-01T00:00:00Z' FROM trajectories WHERE id='a'",
            "origin_conflict",
        ),
        ("DELETE FROM trajectories", "no_trajectory"),
        (
            "INSERT INTO trajectories SELECT 'same',object_id,operator_id,state_source,file_format,point_count,start_at,end_at,NULL,uploaded_at FROM trajectories WHERE id='a'",
            "invalid_metadata",
        ),
        (
            "INSERT INTO trajectories SELECT 'latest',object_id,operator_id,state_source,file_format,point_count,start_at,end_at,NULL,'2025-01-01T00:00:01Z' FROM trajectories WHERE id='a'",
            "invalid_trajectory",
        ),
    ] {
        let mut db = fixture()?;
        db.execute_batch(sql)?;
        let v = execute(&mut db, true, NOW)?;
        assert_eq!(v["items"][0]["reason"], why, "{v}");
        assert!(db.query_row(
            "SELECT norad_id IS NULL FROM objects WHERE id='a'",
            [],
            |r| r.get::<_, bool>(0)
        )?);
    }
    assert_eq!(
        execute(&mut fixture()?, true, NOW + 301000)?["items"][0]["reason"],
        "outside_window"
    );
    Ok(())
}
