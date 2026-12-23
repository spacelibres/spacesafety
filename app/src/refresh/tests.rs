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
    assert_eq!(jobs::record(&mut db, true)?.len(), jobs::ORDER.len());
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

#[test]
fn book_upgrade_and_recovery() -> Result<()> {
    use crate::sources_load::book;
    use std::fs;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let path = root.join("catalogue.db");
    let mut db = Connection::open(&path)?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch(
        "CREATE TABLE refresh_seen(source TEXT PRIMARY KEY,digest TEXT NOT NULL) WITHOUT ROWID;",
    )?;
    let csv = "spacebook-satcat-csv";
    let status = "spacebook-satcat-supplemental";
    let details = "spacebook-satcat-details";
    let headers = spacesafety::catalogue::CATALOGUE_FIELDS
        .iter()
        .filter(|f| f.feed == csv)
        .map(|f| f.path)
        .collect::<Vec<_>>()
        .join(",");
    let archive = |feed: &str| {
        let ext = if feed == csv { "csv" } else { "json" };
        root.join(feed)
            .join("2025-01-01")
            .join(format!("010000-test.{ext}"))
    };
    let write = |db: &Connection, feed: &str, body: &str| -> Result<()> {
        let file = archive(feed);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, body)?;
        let digest = crate::archive_dedupe::digest(&file)?.1;
        db.execute("INSERT INTO source_fetches(id,source_id,started_at,status,path,sha256,seq) VALUES(?1,?1,'','ok','ignored',?2,(SELECT coalesce(max(seq),0)+1 FROM source_fetches)) ON CONFLICT(id) DO UPDATE SET sha256=excluded.sha256", [feed,&digest])?;
        Ok(())
    };
    let check = |db: &Connection| -> Result<String> {
        Ok(db.query_row("SELECT r.name || '/' || s.spacebook_status || '/' || d.name FROM sb_details d JOIN sb_reference r USING(norad_id) JOIN sb_status s USING(spacebook_id)",[],|r|r.get(0))?)
    };
    let reference = format!("{headers}\nSAT,A,42,P,A,XX,1999,S,,90,0,400,300,EA,ORB,uid,SMALL");
    let detail = r#"[{"id":"uid","noradId":42,"name":"Alpha","intlId":"A","discosMsg":{"comspocDerivedMessage":{"adoptedMass":20}},"jMcDowellMsg":{"satcat":"00042"}}]"#;
    let good = r#"[{"id":"uid","status":"ok"}]"#;
    let mut legacy = Connection::open_in_memory()?;
    assert_eq!(book::scheduled(&mut legacy, root)?["mode"], "no_inputs");
    write(&db, details, detail)?;
    assert_eq!(book::scheduled(&mut legacy, root)?["mode"], "details_only");
    write(&db, csv, &reference)?;
    assert!(book::scheduled(&mut legacy, root).is_err());
    write(&db, status, good)?;
    db.execute_batch("INSERT INTO refresh_seen SELECT source_id,sha256 FROM source_fetches")?;
    let plan = jobs::plan(&db, false)?;
    assert!(plan.contains("book") && !plan.contains("load"));
    assert_eq!(plan, jobs::record(&mut db, false)?);
    let process = |db: &Connection, todo: &jobs::Jobs| {
        jobs::process(db, false, todo, |s| match s {
            "book" => book::scheduled(&mut Connection::open(&path)?, root),
            _ => Ok(json!(s)),
        })
    };
    assert_eq!(
        process(&db, &plan)?["steps"]["book"]["result"]["mode"],
        "joint"
    );
    assert_eq!(check(&db)?, "SAT/ok/Alpha");
    assert!(jobs::plan(&db, false)?.is_empty());
    write(&db, status, &good.replace("ok", "ready"))?;
    let todo = jobs::record(&mut db, false)?;
    assert_eq!(todo.iter().collect::<Vec<_>>(), ["book"]);
    assert_eq!(process(&db, &todo)?["failed"], false);
    assert_eq!(check(&db)?, "SAT/ready/Alpha");
    write(&db, csv, &reference.replace("SAT,A", "NEW,A"))?;
    assert!(jobs::plan(&db, false)?.contains("book"));
    write(&db, details, &detail.replace("Alpha", "Beta"))?;
    write(&db, status, &good.replace("uid", "wrong"))?;
    let todo = jobs::record(&mut db, false)?;
    let failed = process(&db, &todo)?;
    assert_eq!(failed["steps"]["book"], "failed");
    for s in ["wide", "classify", "master"] {
        assert_eq!(failed["steps"][s], "blocked");
    }
    assert_eq!(check(&db)?, "SAT/ready/Alpha");
    drop(db);
    let mut db = Connection::open(&path)?;
    fs::remove_file(archive(status))?;
    assert_eq!(
        process(&db, &jobs::record(&mut Connection::open(&path)?, false)?)?["failed"],
        true
    );
    fs::write(archive(status), good)?;
    assert_eq!(process(&db, &todo)?["failed"], true);
    assert_eq!(check(&db)?, "SAT/ready/Alpha");
    write(&db, status, good)?;
    let retry = jobs::record(&mut db, false)?;
    assert_eq!(retry, todo);
    assert_eq!(process(&db, &retry)?["failed"], false);
    assert_eq!(check(&db)?, "NEW/ok/Beta");
    assert!(jobs::record(&mut db, false)?.is_empty());
    Ok(())
}

#[test]
fn scoped_book_preserves_unrelated_jobs_and_cursors() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch(
        "INSERT INTO source_fetches(id,source_id,started_at,status,path,sha256,seq) VALUES
    ('1','space-track-gp','','ok','gp','a',1),
    ('2','spacebook-satcat-details','','ok','details','b',2),
    ('3','spacebook-satcat-csv','','ok','csv','c',3);
    CREATE TABLE refresh_pending(step TEXT PRIMARY KEY) WITHOUT ROWID;
    INSERT INTO refresh_pending VALUES('events');",
    )?;
    let todo = jobs::record_scope(&mut db, false, true)?;
    assert!(
        todo.contains("book")
            && todo.contains("events")
            && todo.contains("wide")
            && !todo.contains("tle")
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM refresh_seen WHERE source='space-track-gp'",
            [],
            |r| r.get::<_, u32>(0)
        )?,
        0
    );
    jobs::process(&db, false, &jobs::Jobs::from(["book".into()]), |s| {
        assert_eq!(s, "book");
        Ok(json!(1))
    })?;
    let next = jobs::record_scope(&mut db, false, true)?;
    assert!(!next.contains("book") && next.contains("events") && next.contains("master"));
    assert!(jobs::plan(&db, false)?.contains("tle"));
    Ok(())
}
