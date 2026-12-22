use super::*;
#[test]
fn journal_recovers_after_restart_and_skips_reused_content() -> Result<()> {
    let t = tempfile::tempdir()?;
    let path = t.path().join("test.db");
    let mut db = Connection::open(&path)?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch(
        "INSERT INTO source_fetches(id,source_id,started_at,status,path,sha256,seq) VALUES
('1','discos-fragmentations','','ok','frag','first',1),
('2','space-track-satcat','','ok','cat','second',2),
('3','space-track-gp','','running','bad','bad',3)",
    )?;
    let p = jobs::plan(&db, false)?;
    assert!(p.contains("events") && !p.contains("tle"));
    assert!(!db.table_exists(None, "refresh_pending")?);
    let pending = jobs::record(&mut db, false)?;
    let r = jobs::process(&db, false, &pending, |s| {
        if s == "wide" {
            Err("private error".into())
        } else {
            Ok(json!(1))
        }
    })?;
    assert_eq!(r["failed"], true);
    assert_eq!(r["steps"]["classify"], "blocked");
    assert_eq!(r["steps"]["events"]["status"], "ok");
    assert!(!r.to_string().contains("private"));
    drop(db);
    let mut db = Connection::open(&path)?;
    let todo = jobs::record(&mut db, false)?;
    assert_eq!(todo.len(), 3);
    let mut steps = vec![];
    let r = jobs::process(&db, false, &todo, |s| {
        steps.push(s.to_owned());
        Ok(json!(1))
    })?;
    assert_eq!(steps, ["wide", "classify", "master"]);
    assert_eq!(r["failed"], false);
    db.execute_batch("INSERT INTO source_fetches(id,source_id,started_at,status,path,sha256,seq) VALUES('4','discos-fragmentations','','unchanged','frag','first',4)")?;
    assert!(jobs::record(&mut db, false)?.is_empty());
    db.execute_batch("UPDATE source_fetches SET status='ok' WHERE id='3'")?;
    let pending = jobs::record(&mut db, false)?;
    let daily = jobs::process(&db, true, &pending, |_| panic!())?;
    assert_eq!(daily["steps"]["master"], "deferred");
    let schedule = jobs::process(&db, false, &pending, |s| {
        assert_eq!(s, "tle");
        Err("failure".into())
    })?;
    assert_eq!(schedule["steps"]["master"], "blocked");
    assert_eq!(jobs::record(&mut db, true)?.len(), 6);
    Ok(())
}
#[test]
fn modes_and_shrinkage() {
    assert!(Mode::parse(false, &["--loop".into(), "--once".into()]).is_err());
    assert!(Mode::parse(true, &["--loop".into()]).is_err());
    assert!(Mode::parse(false, &["--force".into()]).is_err());
    assert!(
        Mode::parse(true, &["--force".into(), "--dry-run".into()])
            .unwrap()
            .preview
    );
    assert_eq!(
        shrank(&json!({"a":1,"b":3,"c":5}), &json!({"a":1,"b":2,"c":null})),
        ["b", "c"]
    );
}
