#![cfg(feature = "sqlite")]
use rusqlite::Connection;
use spacesafety_catalogue::{Catalogue, LeoStatus, Options, Result, Scope, scan_snapshot};
use std::ops::ControlFlow::{Break, Continue};

fn sample() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad,intl,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat VALUES(1,'2020-001A','EA','ORB',NULL,400,410),(2,'2020-001B','EA','ORB','2021',400,410),
    (4,'2020-001D','EA','ORB',NULL,400,410);
    CREATE TABLE space_track_satcat(norad_id,sat_name,intl_des,updated_at);
    INSERT INTO space_track_satcat VALUES(2,'B','2020-001B','2'),(1,'A','2020-001A','1'),(3,'C','2020-001C','3');
    CREATE TABLE sb_reference(norad_id,cospar_id);
    INSERT INTO sb_reference VALUES(1,'2020-001A');
    CREATE TABLE keeptrack_object(norad_id,cospar_id,manufacturer);
    INSERT INTO keeptrack_object VALUES(0,'2020-001A','M'),(3,'2020-001X','wrong');
    PRAGMA query_only=ON")?;
    Ok(db)
}
#[test]
fn ordered_snapshot_and_identity() -> Result<()> {
    let db = sample()?;
    let mut ids = vec![];
    let result = scan_snapshot(&db, Options::default(), |row| {
        let o = row.object;
        assert!(row.elements.is_none());
        ids.push(o.norad_id);
        assert_eq!(
            o.records
                .iter()
                .find(|r| r.table == "space_track_satcat")
                .unwrap()
                .observed_at
                .as_deref(),
            Some(o.norad_id.to_string().as_str())
        );
        match o.norad_id {
            1 => {
                assert_eq!(row.linked_cospar, Some("2020-001A"));
                assert_eq!(o.value("manufacturer"), Some("M"));
            }
            2 => assert_eq!(row.classification, Some(LeoStatus::DecayReported)),
            3 => {
                assert_eq!(row.classification, None);
                assert!(o.quarantine.contains_key("keeptrack"));
                assert_eq!(o.value("manufacturer"), None);
            }
            _ => unreachable!(),
        }
        Ok(Continue(()))
    })?;
    assert_eq!(ids, [1, 2, 3]);
    assert!(result.complete);
    assert_eq!(result.satcat_only["included"], 1);
    assert_eq!(result.tables["keeptrack_object"]["linked_by_cospar"], 1);
    for scope in [Scope::Leo, Scope::Linked] {
        let r = scan_snapshot(
            &db,
            Options {
                scope,
                elements: true,
            },
            |row| {
                assert_eq!(row.object.norad_id, 1);
                assert_eq!(row.elements.unwrap().reason, "no_eligible_set");
                Ok(Continue(()))
            },
        )?;
        assert_eq!(r.visited, 1);
    }
    Ok(())
}
#[test]
fn early_return_and_transaction_ownership() -> Result<()> {
    let db = sample()?;
    let stopped = scan_snapshot(&db, Options::default(), |_| Ok(Break(())))?;
    assert!(!stopped.complete);
    assert_eq!(stopped.visited, 1);
    assert!(db.is_autocommit());
    let err = scan_snapshot(&db, Options::default(), |_| Err("stop".into()))
        .err()
        .unwrap();
    assert_eq!(err.to_string(), "stop");
    assert!(db.is_autocommit());
    let tx = db.unchecked_transaction()?;
    scan_snapshot(&tx, Options::default(), |_| Ok(Continue(())))?;
    assert!(!tx.is_autocommit());
    tx.commit()?;
    Ok(())
}
#[test]
fn missing_inputs_never_become_empty_leo_success() -> Result<()> {
    let db = Connection::open_in_memory()?;
    assert!(
        scan_snapshot(
            &db,
            Options {
                scope: Scope::Leo,
                elements: false
            },
            |_| Ok(Continue(()))
        )
        .is_err()
    );
    let path = std::env::temp_dir().join(format!(
        "ss-missing-{}-{:?}.sqlite",
        std::process::id(),
        std::thread::current().id()
    ));
    assert!(!path.exists());
    assert!(Catalogue::open(&path).is_err());
    assert!(!path.exists());
    Ok(())
}
