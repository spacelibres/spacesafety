use super::*;

fn db() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(crate::screening_schema::SCHEMA)?;
    db.execute_batch("INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('x','op','X',1,0,'t','t'),('y','op','Y',1,0,'t','t'),('z','op','Z',1,0,'t','t');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
        VALUES
        ('old','x','op','definitive','operator_ephemeris','itc','2025-01-01T00:00:00Z','2025-01-04T00:00:00Z',99,'2025-02-01T00:00:00Z','t',1),
        ('current','x','op','definitive','operator_ephemeris','itc','2025-01-02T00:00:00Z','2025-01-05T00:00:00Z',10,'2025-01-01T00:00:00Z','t',2),
        ('hyp','x','op','hypothetical','operator_ephemeris','oem','2025-01-02T00:00:00Z','2025-01-11T00:00:00Z',30,'2025-01-02T00:00:00Z','t',3),
        ('tle','y','op','catalog','tle','tle','2025-01-02T00:00:00Z','2025-01-02T00:00:00Z',1,'2025-01-03T00:00:00Z','t',4),
        ('omm','y','op','catalog','omm','omm','2025-01-02T00:00:00Z','2025-01-02T00:00:00Z',1,'2025-01-04T00:00:00Z','t',5),
        ('opt','z','op','candidate','spacex_optical','utc','2025-01-01T00:00:00Z','2025-01-01T00:01:00Z',6,'2025-01-01T00:00:00Z','t',6),
        ('gp','z','op','catalog','tle','tle','2025-01-02T00:00:00Z','2025-01-02T00:00:00Z',1,'2025-01-03T00:00:00Z','t',7);
        INSERT INTO catalog VALUES ('x','operator_ephemeris','old','before'),('y','tle','tle','before'),('y','omm','omm','before')")?;
    Ok(db)
}

fn entries(db: &Connection) -> Result<String> {
    Ok(db.query_row("SELECT group_concat(trajectory_id,',') FROM (SELECT trajectory_id FROM catalog ORDER BY object_id,state_source)",[],|r|r.get(0))?)
}

#[test]
fn preview_is_read_only_and_apply_is_idempotent() -> Result<()> {
    let mut db = db()?;
    let before = entries(&db)?;
    let r = rebuild(&mut db, true)?;
    assert_eq!(r["objects"], 3);
    assert_eq!(r["preliminary"], 1);
    assert_eq!(r["hypothetical_skipped"], 1);
    assert_eq!(r["remove"], 2);
    assert_eq!(r["insert"], 2);
    assert_eq!(entries(&db)?, before);
    let applied = rebuild(&mut db, false)?;
    assert_eq!(r["sample"], applied["sample"]);
    assert_eq!(entries(&db)?, "current,omm,opt");
    db.execute_batch(
        "CREATE TRIGGER fail BEFORE DELETE ON catalog BEGIN SELECT RAISE(ABORT,'no rewrite'); END;",
    )?;
    assert_eq!(rebuild(&mut db, false)?["unchanged"], 3);
    assert_eq!(
        db.query_row(
            "SELECT updated_at FROM catalog WHERE object_id='y'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "before"
    );
    Ok(())
}

#[test]
fn metadata_failure_empty_rebuild_and_write_error_preserve_catalog() -> Result<()> {
    for sql in [
        "UPDATE trajectories SET operator_id='foreign' WHERE id='current'",
        "UPDATE trajectories SET start_at='2025-02-29T00:00:00Z' WHERE id='old'",
        "UPDATE trajectories SET point_count=0 WHERE id='opt'",
        "UPDATE trajectories SET file_format='itc' WHERE id='gp'",
        "DELETE FROM trajectories",
        "CREATE TRIGGER abort_insert BEFORE INSERT ON catalog BEGIN SELECT RAISE(ABORT,'failure'); END;",
    ] {
        let mut db = db()?;
        let before = entries(&db)?;
        db.execute_batch(sql)?;
        assert!(rebuild(&mut db, false).is_err(), "{sql}");
        assert_eq!(entries(&db)?, before);
    }
    Ok(())
}

#[test]
fn historical_metadata_never_requires_body_access() -> Result<()> {
    let mut db = db()?;
    db.execute_batch(
        "UPDATE trajectories SET file_format='ocm',end_at='2025-01-08T00:00:00Z' WHERE id='old'",
    )?;
    rebuild(&mut db, false)?;
    assert_eq!(entries(&db)?, "old,omm,opt");
    assert!(!db.table_exists(None, "trajectory_files")?);
    Ok(())
}
