use super::*;
fn page(n: u32, total: u32, data: Value) -> Reply {
    let body=serde_json::to_vec(&json!({"data":data,"meta":{"pagination":{"currentPage":n,"totalPages":total}},"links":{"next":"https://invalid.example/page/1"}})).unwrap();
    Reply::Page(body.clone(), body.len() as i64)
}
fn item(id: &str) -> Value {
    json!({"id":id,"attributes":{"name":" A ","satno":"123","mass":2.5,"xSectAvg":"3.1","width":-1,"diameter":0}})
}
#[test]
fn resume_projects_objects() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let group = Group::Objects;
    let first = crawl(&mut db, group, 1, |path, n| {
        assert_eq!(path, "objects");
        assert_eq!(n, 1);
        Ok(page(n, 2, json!([item("a")])))
    })?;
    assert_eq!(first["status"], "partial", "{first}");
    let end = crawl(&mut db, group, 1, |_, n| {
        assert_eq!(n, 2);
        Ok(page(n, 2, json!([{"id":"b","attributes":{"satno":null}}])))
    })?;
    assert_eq!(end["processed"], 1, "{end}");
    assert_eq!(end["received"], 2);
    assert!(db.query_row("SELECT name='A' AND mass=2.5 AND x_sect_avg=3.1 AND width IS NULL AND diameter IS NULL AND norad_id=123 FROM discos_objects",[],|r|r.get::<_,bool>(0))?);
    assert_eq!(
        crawl(&mut db, group, 1, |_, _| panic!())?["status"],
        "not_due"
    );
    Ok(())
}
fn due(db: &Connection) -> Result<()> {
    db.execute_batch("UPDATE data_sources SET last_success_at=datetime('now','-2 days'),last_attempt_at=datetime('now','-2 days');DELETE FROM discos_pause;")?;
    Ok(())
}
#[test]
fn all_resources_and_fragmentation_coordinates() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    let mut seen = std::collections::BTreeSet::new();
    for group in Group::ALL {
        let result = crawl(&mut db, group, u32::MAX, |resource, n| {
            assert!(seen.insert(resource));
            assert_eq!(n, 1);
            let mut row = item("42");
            row["attributes"]["epoch"] = json!("1979-12-15");
            row["attributes"]["latitude"] = json!(0);
            row["attributes"]["longitude"] = json!(181);
            row["attributes"]["altitude"] = json!(450.5);
            row["attributes"]["eventType"] = json!("Collision");
            row["relationships"] = json!({"objects":{"links":{"related":"/api/fragmentations/42/objects"},"data":[{"id":"a"},{"id":"b"}]}});
            Ok(page(1, 1, json!([row])))
        })?;
        assert_eq!(result["status"], "ok", "{group:?}: {result}");
        assert_eq!(result["processed"], group.paths().len());
    }
    assert_eq!(seen.len(), 13);
    assert!(db.query_row("SELECT epoch='1979-12-15' AND event_type='Collision' AND latitude_deg=0 AND longitude_deg IS NULL AND altitude_km=450.5 AND member_count=2 AND objects_url='/api/fragmentations/42/objects' FROM discos_fragmentation",[],|r|r.get::<_,bool>(0))?);
    assert!(db.query_row("SELECT count(*)=11 FROM discos_resource WHERE discos_id='42' AND json_extract(relations,'$.objects[0]')='a'",[],|r|r.get::<_,bool>(0))?);
    assert!(
        db.query_row("SELECT count(*)=0 FROM discos_stage", [], |r| r
            .get::<_, bool>(0))?
    );
    assert!(db.query_row(
        "SELECT count(*)=6 FROM source_fetches WHERE status='ok' AND length(sha256)=64",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}
#[test]
fn transient_failure_resume_and_group_rollback() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let g = Group::Orbits;
    crawl(&mut db, g, 2, |_, _| Ok(page(1, 1, json!([item("old")]))))?;
    due(&db)?;
    let err = crawl(&mut db, g, 2, |resource, _| {
        if resource == "initial-orbits" {
            return Err("private upstream response".into());
        }
        Ok(page(1, 1, json!([item("new")])))
    })?;
    assert_eq!(err["resume"], true);
    assert!(!err.to_string().contains("private"));
    assert!(db.query_row(
        "SELECT count(*)=2 FROM discos_resource WHERE discos_id='old'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert_eq!(
        crawl(&mut db, g, 2, |_, _| panic!())?["status"],
        "retry_later"
    );
    due(&db)?;
    let report = crawl(&mut db, g, 1, |resource, n| {
        assert_eq!(resource, "initial-orbits");
        Ok(page(n, 1, json!([item("new")])))
    })?;
    assert_eq!(report["status"], "ok");
    assert!(db.query_row(
        "SELECT count(*)=2 FROM discos_resource WHERE discos_id='new'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}
#[test]
fn changed_repeated_truncated_and_disallowed_pages_never_publish() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let g = Group::Objects;
    crawl(&mut db, g, 1, |_, _| Ok(page(1, 1, json!([item("old")]))))?;
    for case in 0..8 {
        due(&db)?;
        let report = crawl(&mut db, g, 2, |_, n| {
            if n == 1 {
                return Ok(page(1, 2, json!([item("a")])));
            }
            Ok(match case {
                0 => page(2, 3, json!([item("b")])),
                1 => page(2, 2, json!([item("a")])),
                2 => page(1, 2, json!([item("b")])),
                3 => page(2, 2, json!([])),
                4 => Reply::Page(b"{".to_vec(), 1),
                5 => page(2, 2, json!([{"id":"b","attributes":{"ocm":"not allowed"}}])),
                6 => Reply::Page(
                    serde_json::to_vec(
                        &json!({"data":[item("b")],"meta":{"pagination":{"totalElements":5}}}),
                    )?,
                    12,
                ),
                _ => page(2, 2, json!([{"id":"bad"}])),
            })
        })?;
        assert_eq!(report["status"], "failed", "case {case}");
        assert!(db.query_row(
            "SELECT count(*)=1 AND min(discos_id)='old' FROM discos_objects",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        assert!(
            db.query_row("SELECT count(*)=0 FROM discos_stage", [], |r| r
                .get::<_, bool>(0))?
        );
    }
    Ok(())
}
#[test]
fn without_metadata_requires_empty_end_and_reopens_file() -> Result<()> {
    let path = std::env::temp_dir().join(store::uuid(&Connection::open_in_memory()?)?);
    let g = Group::Launches;
    for i in 1..=3 {
        let mut db = Connection::open(&path)?;
        let report = crawl(&mut db, g, 1, |_, page| {
            assert_eq!(page, i);
            let rows = if page < 3 {
                vec![item(&page.to_string())]
            } else {
                vec![]
            };
            Ok(Reply::Page(serde_json::to_vec(&json!({"data":rows}))?, 42))
        })?;
        assert_eq!(report["status"], if i < 3 { "partial" } else { "ok" });
        if i == 3 {
            assert_eq!(report["processed"], 2);
        }
    }
    std::fs::remove_file(path)?;
    Ok(())
}
#[test]
fn stale_worker_and_shared_token_pause() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch(include_str!("work.sql"))?;
    let g = Group::Objects;
    let Claim::Work(mut old) = Job::claim(&mut db, g)? else {
        panic!()
    };
    assert_eq!(crawl(&mut db, g, 1, |_, _| panic!())?["status"], "running");
    db.execute("UPDATE discos_work SET expires=0", [])?;
    let latest = crawl(&mut db, g, 1, |_, _| {
        Ok(page(1, 1, json!([item("current")])))
    })?;
    assert_eq!(latest["status"], "ok");
    let Reply::Page(raw, bytes) = page(1, 1, json!([item("late")])) else {
        panic!()
    };
    assert!(old.accept(&mut db, &raw, bytes, true).is_err());
    assert_eq!(old.fail(&mut db, "late", true, 0)?["reason"], "superseded");
    assert!(
        db.query_row("SELECT discos_id='current' FROM discos_objects", [], |r| {
            r.get::<_, bool>(0)
        })?
    );
    for denied in [false, true] {
        due(&db)?;
        let result = crawl(&mut db, g, 1, |_, _| {
            Ok(if denied {
                Reply::Denied
            } else {
                Reply::Limited(180000)
            })
        })?;
        assert_eq!(result["status"], "failed");
        assert_eq!(
            crawl(&mut db, Group::Reference, 1, |_, _| panic!())?["status"],
            "retry_later"
        );
    }
    db.execute("UPDATE data_sources SET enabled=0", [])?;
    assert_eq!(crawl(&mut db, g, 1, |_, _| panic!())?["status"], "disabled");
    assert_eq!(retry_ms(Some("123")), 123000);
    assert_eq!(retry_ms(None), 300000);
    Ok(())
}

#[test]
fn size_limit_and_sql_failure_rollback() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let g = Group::Fragmentations;
    crawl(&mut db, g, 1, |_, _| {
        Ok(page(1, 1, json!([item("initial")])))
    })?;
    due(&db)?;
    crawl(&mut db, g, 1, |_, _| Ok(page(1, 2, json!([item("a")]))))?;
    db.execute(
        "UPDATE discos_work SET cursor=json_set(cursor,'$.expanded',268435456)",
        [],
    )?;
    assert_eq!(
        crawl(&mut db, g, 1, |_, _| Ok(page(2, 2, json!([item("b")]))))?["status"],
        "failed"
    );
    due(&db)?;
    db.execute_batch("CREATE TRIGGER reject_fragment BEFORE INSERT ON discos_fragmentation BEGIN SELECT RAISE(ABORT,'test');END")?;
    assert_eq!(
        crawl(&mut db, g, 1, |_, _| Ok(page(1, 1, json!([item("new")]))))?["status"],
        "failed"
    );
    assert!(db.query_row(
        "SELECT discos_id='initial' FROM discos_fragmentation",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}
