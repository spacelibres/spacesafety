use super::*;
use crate::{catalogue, fleet};

const CAT: &str = r#"[{"noradId":42,"intlId":"2024-001A"},{"noradId":43,"intlId":""}]"#;
const ROW: &str = r#"{"NORAD_CAT_ID":42,"OBJECT_ID":"2024-001A","CCSDS_OMM_VERS":"3.0","CENTER_NAME":"EARTH","REF_FRAME":"TEME","TIME_SYSTEM":"UTC","MEAN_ELEMENT_THEORY":"SGP4","EPHEMERIS_TYPE":"0","CLASSIFICATION_TYPE":"U","EPOCH":"2025-01-01T23:59:59.000000","MEAN_MOTION":15.5,"ECCENTRICITY":0.001,"INCLINATION":51.5,"RA_OF_ASC_NODE":1,"ARG_OF_PERICENTER":2,"MEAN_ANOMALY":3,"BSTAR":0.0001,"TLE_LINE1":"not persisted"}"#;

fn load(db: &mut Connection, source: Source, body: &str) -> Result<()> {
    let n = catalogue::stage(db, source, &mut body.as_bytes())?;
    let tx = db.transaction()?;
    catalogue::publish(&tx, source, n, None)?;
    tx.commit()?;
    Ok(())
}
fn seeded() -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    public::prepare(&db)?;
    db.execute_batch(SCHEMA)?;
    load(&mut db, Source::BookCat, CAT)?;
    load(&mut db, Source::BookOmm, &format!("[{ROW}]"))?;
    db.execute_batch(
        "INSERT INTO ct_satcat(norad,name,intl,kind,center,orbit_type,perigee,apogee)
        VALUES(42,'demo','2024-001A','DEB','EA','ORB',400,420)",
    )?;
    Ok(db)
}
#[test]
fn rejected_batches_never_replace_a_snapshot() -> Result<()> {
    let mut db = seeded()?;
    let valid = format!("[{ROW}]");
    for bad in [
        format!("[{ROW},{ROW}]"),
        format!("[{ROW}"),
        format!("{valid}trash"),
        valid.replace("2025-", "2024-"),
        valid.replace("SGP4", "SGP4-XP"),
        valid.replace("\"0\"", "\"4\""),
        valid.replace("EARTH", "MOON"),
        valid.replace("TEME", "ITRF"),
        valid.replace("UTC", "TAI"),
        valid.replace("0.001,", "1.0,"),
        valid.replace("51.5", "181.5"),
        valid.replace("2025-01-01", "2025-02-29"),
    ] {
        assert!(load(&mut db, Source::BookOmm, &bad).is_err());
        assert_eq!(
            db.query_row("SELECT epoch FROM sb_omm", [], |r| r.get::<_, String>(0))?,
            "2025-01-01T23:59:59.000000Z"
        );
    }
    assert!(load(&mut db, Source::BookCat, &CAT.replace("42", "43")).is_err());
    assert!(
        load(
            &mut db,
            Source::BookCat,
            &CAT.replace("intlId", "decayDate")
        )
        .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sb_catalogue WHERE intl IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert!(db.prepare("SELECT tle_line1 FROM sb_omm").is_err());
    Ok(())
}
#[test]
fn exact_identity_public_precedence_and_decay() -> Result<()> {
    let db = seeded()?;
    db.execute_batch("CREATE TABLE environment_snapshot(source,last_observed);
        INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');
        CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
        INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);")?;
    let at = "2025-01-01T23:59:59Z"
        .parse::<spacesafety_gp::chrono::DateTime<spacesafety_gp::chrono::Utc>>()?;
    let tr = crate::frames::Orientation::default().at(&db, at.timestamp_millis())?;
    let inspect = |all: bool| -> Result<(usize, usize, usize)> {
        let sql = fleet::query(&db, false, all)?.unwrap();
        assert!(!sql.contains("space_track"));
        let mut report = fleet::Coverage::default();
        report.scan(
            &mut db.prepare(&sql)?.query(["demo"])?,
            all,
            at,
            &tr,
            10,
            |id, _, _, _| assert_eq!(id, 42),
        )?;
        Ok((report.book, report.shown_ct(), report.counts.missing))
    };
    for all in [true, false] {
        assert_eq!(inspect(all)?, (1, 0, 0));
    }
    db.execute_batch("UPDATE sb_catalogue SET intl='2024-001B'")?;
    assert_eq!(inspect(false)?, (0, 0, 1));
    db.execute_batch("UPDATE sb_catalogue SET intl='2024-001A',decay='2024-12-31'")?;
    assert_eq!(inspect(false)?, (0, 0, 1));
    db.execute_batch("UPDATE sb_catalogue SET decay=NULL; UPDATE ct_satcat SET intl=NULL")?;
    assert_eq!(inspect(false)?, (0, 0, 1));
    db.execute_batch("UPDATE ct_satcat SET intl='2024-001A';
    INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar)
    VALUES(42,'demo','2025-01-01T00:00:00Z',15.5,0.001,51,1,2,3,0,0)")?;
    for all in [true, false] {
        assert_eq!(inspect(all)?, (0, 1, 0));
    }
    db.execute_batch("UPDATE ct_gp SET epoch='2024-12-15T00:00:00Z'")?;
    for all in [true, false] {
        assert_eq!(inspect(all)?, (1, 0, 0));
    }
    db.execute_batch("UPDATE sb_catalogue SET intl='2024-001B'")?;
    assert_eq!(inspect(true)?, (0, 0, 0));
    db.execute_batch(
        "UPDATE sb_catalogue SET intl='2024-001A'; UPDATE sb_omm SET epoch='2099-01-01T00:00:00Z'",
    )?;
    assert_eq!(inspect(false)?, (0, 0, 0));
    Ok(())
}
