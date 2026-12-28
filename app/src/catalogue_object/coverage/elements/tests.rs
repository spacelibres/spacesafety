use super::*;
use crate::catalogue_object::query::lookup;

pub(super) fn sample() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat VALUES(42,'EA','ORB',NULL,400,410);
    CREATE TABLE space_track_satcat(norad_id,intl_des,decay);
    INSERT INTO space_track_satcat VALUES(42,'2020-001A',NULL);
    CREATE TABLE sb_catalogue(norad,intl,decay);
    INSERT INTO sb_catalogue VALUES(42,'2020-001A',NULL);
    CREATE TABLE space_track_gp(norad_id,epoch);
    INSERT INTO space_track_gp VALUES(42,'2026-01-02T00:00:00.123Z');
    CREATE TABLE space_track_omm(norad_id,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO space_track_omm VALUES(42,'2026-01-02T00:00:00.123000000Z',15.5,0.001,51.6,30.,40.,50.,0,0.0001);
    CREATE TABLE sb_omm AS SELECT norad_id AS norad,'2020-001A' AS intl,'2026-01-02T00:00:00.123000Z' AS epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar FROM space_track_omm;")?;
    Ok(db)
}
#[test]
fn coherent_elements() -> Result<()> {
    let db = sample()?;
    for (sql, reason, provider) in [
        ("", "identical", Some("space-track")),
        ("UPDATE sb_omm SET anomaly=51", "same_epoch_conflict", None),
        (
            "UPDATE sb_omm SET epoch='2026-01-02T00:00:00.123000001Z',anomaly=51",
            "book_newer",
            Some("spacebook"),
        ),
        (
            "UPDATE sb_omm SET epoch='2026-01-02T00:00:00.122999999Z'",
            "track_newer",
            Some("space-track"),
        ),
        (
            "UPDATE space_track_satcat SET decay='2026-01-04'",
            "decay_reported",
            None,
        ),
        (
            "DELETE FROM space_track_omm",
            "book_only",
            Some("spacebook"),
        ),
        ("DROP TABLE sb_omm", "track_only", Some("space-track")),
        (
            "DROP TABLE space_track_omm;DROP TABLE sb_omm",
            "no_eligible_set",
            None,
        ),
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(sql)?;
        let out = lookup(&db, None, 42)?;
        let e = &out["gp_elements"];
        assert_eq!(e["reason"], reason, "{sql}");
        assert_eq!(e["selected_provider"], json!(provider));
        if reason == "book_newer" {
            assert_eq!(e["spacebook"]["elements"]["mean_anomaly_deg"], 51.);
            assert_eq!(e["space-track"]["elements"]["mean_anomaly_deg"], 50.);
        }
        let tally = audit(&db, false, false)?;
        assert!(tally["all"].get("joint").is_none());
        assert_eq!(tally["all"]["reasons"][reason], 1);
        assert_eq!(tally["leo"]["selected"], u64::from(provider.is_some()));
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    Ok(())
}
#[test]
fn exclude_untrusted_sets() -> Result<()> {
    let db = sample()?;
    for (sql, site, state) in [
        ("DROP TABLE space_track_gp", "space-track", "missing_gp"),
        ("DELETE FROM space_track_gp", "space-track", "unpaired_gp"),
        (
            "UPDATE space_track_gp SET epoch='2026-01-02T00:00:00.123000001Z'",
            "space-track",
            "epoch_mismatch",
        ),
        (
            "UPDATE sb_omm SET intl='2020-002A'",
            "spacebook",
            "identity_conflict",
        ),
        ("UPDATE sb_omm SET epoch='?'", "spacebook", "invalid_epoch"),
        (
            "UPDATE sb_omm SET motion=NULL",
            "spacebook",
            "invalid_elements",
        ),
        (
            "UPDATE sb_omm SET ephemeris=4",
            "spacebook",
            "unsupported_ephemeris",
        ),
        (
            "UPDATE sb_omm SET eccentricity=1",
            "spacebook",
            "invalid_elements",
        ),
        (
            "INSERT INTO sb_omm SELECT * FROM sb_omm",
            "spacebook",
            "ambiguous",
        ),
        (
            "DELETE FROM sb_catalogue",
            "spacebook",
            "unconfirmed_identity",
        ),
        (
            "UPDATE sb_catalogue SET intl='2020-002A'",
            "spacebook",
            "quarantined",
        ),
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(sql)?;
        let out = lookup(&db, None, 42)?;
        let e = &out["gp_elements"][site];
        assert_eq!(e["state"], state, "{sql}");
        assert!(e["elements"].is_null());
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    Ok(())
}

#[test]
fn public_match_is_never_a_vote() -> Result<()> {
    let db = sample()?;
    db.execute_batch(
        "UPDATE sb_omm SET anomaly=51;
        ALTER TABLE ct_satcat ADD COLUMN intl;
        UPDATE ct_satcat SET intl='2020-001A';
        CREATE TABLE ct_gp AS SELECT *,'U' classification FROM sb_omm;",
    )?;
    for (sql, expected) in [
        ("", "matches_book"),
        ("UPDATE ct_gp SET anomaly=50", "matches_track"),
        ("UPDATE ct_gp SET bstar=0.002", "matches_neither"),
        (
            "UPDATE ct_gp SET epoch='2026-01-02T00:00:00.123000001Z'",
            "different_epoch",
        ),
        ("UPDATE ct_gp SET intl='2020-001B'", "identity_conflict"),
        ("UPDATE ct_satcat SET intl='2020-001B'", "identity_conflict"),
        (
            "UPDATE ct_satcat SET decay='2026-01-03'",
            "ineligible_reference",
        ),
        (
            "UPDATE ct_gp SET classification='S'",
            "ineligible_reference",
        ),
        ("UPDATE ct_gp SET eccentricity=2", "invalid_elements"),
        ("INSERT INTO ct_gp SELECT * FROM ct_gp", "ambiguous"),
        ("DELETE FROM ct_gp", "no_match"),
        ("DROP TABLE ct_gp", "missing_table"),
        (
            "CREATE VIEW ct_all_gp AS SELECT * FROM ct_gp",
            "matches_book",
        ),
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(sql)?;
        let out = lookup(&db, None, 42)?;
        let e = &out["gp_elements"];
        assert_eq!(e["conflict"]["fields"], json!(["mean_anomaly_deg"]));
        assert_eq!(e["conflict"]["reference"], expected, "{sql}");
        assert!(e["selected_provider"].is_null());
        let tally = audit(&db, true, false)?;
        assert_eq!(tally["all"]["conflict_reference"][expected], 1, "{sql}");
        assert_eq!(tally["all"]["conflict_fields"]["mean_anomaly_deg"], 1);
        if sql.starts_with("UPDATE ct_satcat SET decay") {
            assert_eq!(tally["leo"]["objects"], 0);
            assert_eq!(tally["leo"]["conflict_reference"], json!({}));
            assert!(tally["leo"].get("separation").is_none());
        } else {
            assert_eq!(tally["leo"], tally["all"], "{sql}");
        }
        for k in ["epoch", "plus_24h"] {
            let s = &tally["all"]["separation"][k];
            assert_eq!(s["samples"], 1);
            assert_eq!(s["max_m"], s["rms_m"]);
            assert!(s["max_m"].as_f64().unwrap() > 0.);
        }
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    Ok(())
}

#[test]
fn failed_samples_never_reduce_rms() {
    let mut d = Distances::default();
    d.add(None);
    assert!(d.rms_m.is_none());
    d.add(Some(3.));
    d.add(Some(4.));
    assert_eq!((d.samples, d.failed, d.max_m), (2, 1, Some(4.)));
    assert!((d.rms_m.unwrap() - 12.5_f64.sqrt()).abs() < 1e-12);
}
