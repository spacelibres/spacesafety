use super::*;
use serde_json::json;
pub(in crate::space_track) fn row(id: u32) -> Value {
    json!({"NORAD_CAT_ID":id,"OBJECT_NAME":"TEST","EPOCH":"2000-06-27T18:50:19.733568","CENTER_NAME":"EARTH","REF_FRAME":"TEME","TIME_SYSTEM":"UTC","MEAN_ELEMENT_THEORY":"SGP4","CLASSIFICATION_TYPE":"U","EPHEMERIS_TYPE":"0","MEAN_MOTION":"10.82419157","ECCENTRICITY":"0.1859667","INCLINATION":"34.2682","RA_OF_ASC_NODE":"348.7242","ARG_OF_PERICENTER":"331.7664","MEAN_ANOMALY":"19.3264","BSTAR":"0.000028098"})
}
#[test]
fn original_pair_requires_matching_orbit() {
    let mut r = row(5);
    let lines = super::super::tests::tle(5);
    let mut t = lines.lines().skip(1);
    r["TLE_LINE1"] = json!(t.next());
    r["TLE_LINE2"] = json!(t.next());
    assert!(Record::parse(&r).unwrap().lines(&r).is_some());
    for (key, value) in [
        ("NORAD_CAT_ID", json!(999999999)),
        ("EPOCH", json!("2000-06-27T18:50:20")),
        ("INCLINATION", json!(44)),
        ("TLE_LINE1", Value::Null),
    ] {
        let mut bad = r.clone();
        bad[key] = value;
        assert!(Record::parse(&bad).unwrap().lines(&bad).is_none());
    }
}
#[test]
fn rejects_invalid_numeric_or_reference_fields() {
    for (key, value) in [
        ("NORAD_CAT_ID", json!(1000000000)),
        ("EPOCH", json!("bad")),
        ("INCLINATION", json!(181)),
        ("ECCENTRICITY", json!(1)),
        ("BSTAR", json!("NaN")),
        ("REF_FRAME", json!("ITRF")),
        ("MEAN_MOTION", json!(0)),
        ("TIME_SYSTEM", json!("GPS")),
    ] {
        let mut bad = row(5);
        bad[key] = value;
        assert!(Record::parse(&bad).is_err());
    }
}
#[test]
fn scoped_numeric_snapshot_preserves_previous_on_failure() -> crate::Result<()> {
    use super::super::{Feed, catalogue::Snapshot};
    let mut db = Connection::open_in_memory()?;
    let input = serde_json::to_vec(&(1..=8000).map(|i| row(900000000 + i)).collect::<Vec<_>>())?;
    let snapshot = Snapshot::read(&mut db, Feed::Gp, &mut input.as_slice())?;
    let tx = db.transaction()?;
    snapshot.publish(&tx, "now")?;
    tx.commit()?;
    assert!(crate::fleet::query(&db, false, true)?.is_none());
    let sql = crate::fleet::query(&db, true, true)?.unwrap();
    let check = |db: &Connection| -> crate::Result<()> {
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(["900000001"])?;
        let r = rows.next()?.unwrap();
        assert_eq!(r.get::<_, String>(13)?, "");
        assert_eq!(r.get::<_, f64>(25)?, 10.82419157);
        Ok(())
    };
    check(&db)?;
    // Use the same validated staging tables. Count actual writes, not input rows.
    let tx = db.transaction()?;
    let before = tx.total_changes();
    assert_eq!(snapshot.publish(&tx, "repeat")?, 8000);
    assert_eq!(tx.total_changes(), before);
    tx.execute_batch(
        "UPDATE temp.st_stage SET name='Corrected' WHERE norad_id=900000001;
      UPDATE temp.st_omm SET bstar=0.5 WHERE norad_id=900000002;",
    )?;
    let before = tx.total_changes();
    snapshot.publish(&tx, "changed")?;
    assert_eq!(tx.total_changes() - before, 2);
    assert!(tx.query_row(
        "SELECT count(*)=1 FROM space_track_gp WHERE name='Corrected' AND updated_at='changed'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert!(tx.query_row("SELECT bstar=0.5 AND updated_at='now' FROM space_track_omm JOIN space_track_gp USING(norad_id) WHERE norad_id=900000002",[],|r|r.get::<_,bool>(0))?);
    tx.execute_batch(
        "UPDATE temp.st_stage SET epoch='1999-01-01',name='old' WHERE norad_id=900000001;
      UPDATE temp.st_omm SET epoch='1999-01-01' WHERE norad_id=900000001;",
    )?;
    let before = tx.total_changes();
    snapshot.publish(&tx, "older")?;
    assert_eq!(tx.total_changes(), before);
    tx.rollback()?;
    check(&db)?;
    for bad in [
        json!([row(5), row(5)]),
        json!([row(6), {}]),
        json!([row(7)]),
    ] {
        assert!(Snapshot::read(&mut db, Feed::Gp, &mut bad.to_string().as_bytes()).is_err());
        check(&db)?;
    }
    Ok(())
}
