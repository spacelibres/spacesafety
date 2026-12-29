use super::*;

#[test]
fn vault_access_requires_explicit_flag() {
    let parse =
        |args: &[&str]| Options::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(!parse(&[]).unwrap().vault);
    let o = parse(&[
        "--only",
        "fragmentations",
        "--windows-vault",
        "--max-pages",
        "8",
    ])
    .unwrap();
    assert!(o.vault && o.only == Some(Group::Fragmentations) && o.budget == Some(8));
    assert!(parse(&["--windows-vault", "--windows-vault"]).is_err());
    assert!(parse(&["--only", "--windows-vault"]).is_err());
}
fn page(n: u32, total: u32, data: Value) -> Reply {
    let body=serde_json::to_vec(&json!({"data":data,"meta":{"pagination":{"currentPage":n,"totalPages":total}},"links":{"next":(n<total).then_some("https://invalid.example/page/1")}})).unwrap();
    Reply::Page(body.clone(), body.len() as i64)
}
fn item(id: &str) -> Value {
    json!({"id":id,"attributes":{"name":" A ","satno":"123","mass":2.5,"xSectAvg":"3.1","width":-1,"diameter":0}})
}
#[test]
fn ordered_object_checkpoint() -> Result<()> {
    for (last, legacy, expected) in [
        (201, false, "ok"),
        (199, false, "failed"),
        (201, true, "ok"),
    ] {
        let mut db = Connection::open_in_memory()?;
        let group = Group::Objects;
        let reply = |n, rows: Vec<Value>| {
            let body=serde_json::to_vec(&json!({"data":rows,"meta":{"pagination":{"currentPage":n,"totalPages":2,"pageSize":100}}})).unwrap();
            Reply::Page(body.clone(), body.len() as i64)
        };
        // 199 is out of order but not a duplicate, so the primary key alone cannot reject it.
        let first = || (1..=100).map(|i| item(&(2 * i).to_string())).collect();
        assert_eq!(
            crawl(&mut db, group, 1, |_, _| Ok(reply(1, first())))?["status"],
            "partial"
        );
        if legacy {
            db.execute("UPDATE discos_work SET cursor=json_remove(cursor,'$.ordered_objects','$.last_object_id')",[])?;
        }
        let mut pages = vec![];
        let result = crawl(&mut db, group, 2, |_, n| {
            pages.push(n);
            Ok(reply(
                n,
                if n == 1 {
                    first()
                } else {
                    vec![item(&last.to_string())]
                },
            ))
        })?;
        assert_eq!(pages, if legacy { vec![1, 2] } else { vec![2] });
        assert_eq!(result["status"], expected);
    }
    Ok(())
}
#[test]
fn numbered_minimum_area_is_available_in_catalogue() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut first = item("min");
    first["attributes"]["xSectMin"] = json!(0);
    let r = crawl(&mut db, Group::Objects, 1, |_, n| {
        Ok(page(
            n,
            1,
            json!([first,{"id":"negative","attributes":{"satno":124,"xSectMin":-1}}]),
        ))
    })?;
    assert_eq!(
        r["field_audit"]["known"]["attributes.xSectMin"]["parsed_empty"],
        1
    );
    let obj = spacesafety_catalogue::query::lookup(&db, None, 123)?;
    let area = &obj["fields"]["cross_section_min_m2"];
    assert_eq!(area["value"], "0");
    assert_eq!(area["unit"], "m²");
    assert!(area["evidence"][0]["excluded"].is_null());
    assert_eq!(obj["fields"]["cross_section_avg_m2"]["value"], "3.1");
    let other = spacesafety_catalogue::query::lookup(&db, None, 124)?;
    assert!(other["fields"]["cross_section_min_m2"]["value"].is_null());
    Ok(())
}
#[test]
fn status_and_fragment_counts_are_independent_of_identity() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut first = item("10");
    first["attributes"]["active"] = json!(false);
    first["attributes"]["vimpelId"] = json!(9999);
    first["attributes"]["cataloguedFragments"] = json!(8);
    first["attributes"]["onOrbitCataloguedFragments"] = json!(0);
    let second = json!({"id":"11","attributes":{"active":null,"cataloguedFragments":-1,"onOrbitCataloguedFragments":1.5,"vimpelId":123}});
    let report = crawl(&mut db, Group::Objects, 1, |_, n| {
        Ok(page(n, 1, json!([first, second])))
    })?;
    assert_eq!(report["numbered"], 1);
    assert_eq!(
        report["field_audit"]["known"]["attributes.active"]["nonempty"],
        1
    );
    assert_eq!(
        report["field_audit"]["known"]["attributes.cataloguedFragments"]["parsed_empty"],
        1
    );
    assert!(db.query_row("SELECT active IS NULL AND catalogued_fragments IS NULL AND on_orbit_catalogued_fragments IS NULL AND norad_id IS NULL AND vimpel_id=123 FROM discos_objects WHERE discos_id='11'",[],|r|r.get::<_,bool>(0))?);
    let obj = spacesafety_catalogue::query::lookup(&db, None, 123)?;
    for (field, expected) in [
        ("discos_active", "0"),
        ("discos_catalogued_fragments", "8"),
        ("discos_on_orbit_catalogued_fragments", "0"),
        ("discos_vimpel_id", "9999"),
    ] {
        assert_eq!(obj["fields"][field]["value"], expected);
    }
    Ok(())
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
        Ok(page(
            n,
            2,
            json!([{"id":"b","attributes":{"satno":null,"name":"Pending","mass":12,"xSectMin":0}}]),
        ))
    })?;
    assert_eq!(end["processed"], 2, "{end}");
    assert_eq!(end["numbered"], 1);
    assert_eq!(end["unlinked"], 1);
    assert!(db.query_row("SELECT norad_id IS NULL AND name='Pending' AND mass=12 AND x_sect_min=0 FROM discos_objects WHERE discos_id='b'",[],|r|r.get::<_,bool>(0))?);
    assert_eq!(end["received"], 2);
    assert_eq!(end["field_audit"]["rows"], 2);
    assert_eq!(
        end["field_audit"]["known"]["attributes.width"]["parsed_empty"],
        1
    );
    assert_eq!(
        end["field_audit"]["known"]["attributes.xSectMin"]["nonempty"],
        1
    );
    let root = tempfile::tempdir()?;
    let latest =
        crate::field_audit::report(&db, root.path())?["latest_input"]["discos-objects"].clone();
    assert_eq!(latest["state"], "same_batch");
    assert_eq!(latest["projected_nonempty"]["cross_section_min_m2"], 1);
    assert_eq!(latest["projected_nonempty"]["norad_id"], 1);
    assert_eq!(latest["input"], end["field_audit"]);
    assert!(db.query_row("SELECT name='A' AND mass=2.5 AND x_sect_avg=3.1 AND width IS NULL AND diameter IS NULL AND norad_id=123 FROM discos_objects WHERE discos_id='a'",[],|r|r.get::<_,bool>(0))?);
    assert_eq!(
        crawl(&mut db, group, 1, |_, _| panic!())?["status"],
        "not_due"
    );
    Ok(())
}
#[test]
fn pending_never_hides_numbered_loss() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let g = Group::Objects;
    let pending = json!({"id":"pending","attributes":{"satno":0,"cosparId":"2020-001A","mass":32}});
    let first = crawl(&mut db, g, 1, |_, _| {
        Ok(page(1, 1, json!([item("a"), pending])))
    })?;
    assert_eq!(first["unlinked"], 1);
    for bad in [
        Value::Null,
        json!(-1),
        json!(1.5),
        json!(1000000000),
        json!("1e2"),
    ] {
        due(&db)?;
        let r = crawl(&mut db, g, 1, |_, _| {
            Ok(page(
                1,
                1,
                json!([{"id":"a","attributes":{"satno":bad}},pending]),
            ))
        })?;
        assert_eq!(r["status"], "failed");
        assert_eq!(
            db.query_row(
                "SELECT norad_id FROM discos_objects WHERE discos_id='a'",
                [],
                |r| r.get::<_, u32>(0)
            )?,
            123
        );
    }
    due(&db)?;
    let r = crawl(&mut db, g, 1, |_, _| {
        Ok(page(
            1,
            1,
            json!([item("a"),{"id":"pending","attributes":{"satno":"00042","mass":32}}]),
        ))
    })?;
    assert_eq!(r["unlinked"], 0);
    assert_eq!(r["numbered"], 2);
    assert!(db.query_row(
        "SELECT norad_id=42 AND mass=32 FROM discos_objects WHERE discos_id='pending'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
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
    let Claim::Work(mut old) = Job::claim(&mut db, g, None)? else {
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

#[test]
fn six_archives_and_thirteen_resources_round_trip() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    let report = archive::download(&mut db, root.path(), &Group::ALL, 20, |resource, n| {
        assert_eq!(n, 1);
        let mut row = item("42");
        row["attributes"]["extra"] = json!({"kept":[1,"text"]});
        row["relationships"] = json!({"objects":{"links":{"related":"/api/fragmentations/42/objects"},"data":[{"id":"a"}]}});
        if resource == "objects" {
            row["type"] = json!("object");
        }
        Ok(page(n, 1, json!([row])))
    })?;
    assert_eq!(report["failed"], false, "{report}");
    assert_eq!(report["pages_requested"], 13);
    let check = archive::verify(root.path(), &Group::ALL, None)?;
    for g in Group::ALL {
        let result = &report["rows"][g.id()]["result"];
        let verified = &check["rows"][g.id()];
        assert_eq!(verified["rows"], g.paths().len());
        assert_eq!(verified["sha256"], result["archive_sha256"]);
        assert_eq!(result["archive_created"], true);
        let file = std::path::Path::new(result["archive"].as_str().unwrap());
        let raw: Value = serde_json::from_slice(&std::fs::read(file)?)?;
        assert_eq!(raw["data"][0]["attributes"]["extra"]["kept"][1], "text");
        assert_eq!(
            raw["data"][0]["relationships"]["objects"]["data"][0]["id"],
            "a"
        );
        if g == Group::Objects {
            let (_, r) = crate::sources_load::stage(
                &Connection::open_in_memory()?,
                crate::sources_load::Source::Discos,
                file,
            )?;
            assert_eq!(r["imported"], 1)
        }
    }
    let events = crate::event_import::run(&[
        "--check".into(),
        "--db".into(),
        root.path()
            .join("empty.sqlite")
            .to_string_lossy()
            .into_owned(),
        "--only".into(),
        "frag".into(),
        "--archive-root".into(),
        root.path().to_string_lossy().into_owned(),
    ])?;
    assert_eq!(events["feeds"]["frag"]["rows"], 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM discos_archive_stage", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM source_fetches WHERE path IS NOT NULL AND length(sha256)=64",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        6
    );
    Ok(())
}

#[test]
fn archive_budget_reopen_and_checkpoint_isolation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("state.sqlite");
    let g = Group::Orbits;
    let mut db = Connection::open(&path)?;
    let partial = archive::download(&mut db, root.path(), &[Group::Launches, g], 2, |_, n| {
        Ok(page(n, 1, json!([item("1")])))
    })?;
    assert_eq!(partial["partial"], true, "{partial}");
    assert_eq!(partial["pages_requested"], 2);
    assert!(archive::verify(root.path(), &[g], None).is_err());
    drop(db);
    let mut db = Connection::open(&path)?;
    assert_eq!(
        crawl(&mut db, g, 1, |_, _| panic!())?["status"],
        "checkpoint_conflict"
    );
    let other = tempfile::tempdir()?;
    assert_eq!(
        crawl_mode(&mut db, g, 1, Some(other.path()), |_, _| panic!())?["status"],
        "checkpoint_conflict"
    );
    let limited = crawl_mode(&mut db, g, 1, Some(root.path()), |p, _| {
        assert_eq!(p, "initial-orbits");
        Ok(Reply::Limited(60000))
    })?;
    assert_eq!(limited["resume"], true);
    assert_ne!(
        crawl_mode(&mut db, g, 1, Some(root.path()), |_, _| panic!())?["status"],
        "ok"
    );
    due(&db)?;
    let finish = crawl_mode(&mut db, g, 1, Some(root.path()), |p, n| {
        assert_eq!(p, "initial-orbits");
        Ok(page(n, 1, json!([item("1")])))
    })?;
    assert_eq!(finish["received"], 2, "{finish}");
    assert_eq!(
        archive::verify(root.path(), &[g], None)?["rows"][g.id()]["rows"],
        2
    );
    Ok(())
}

#[test]
fn archive_failures_keep_previous_and_drop_incomplete() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let root = tempfile::tempdir()?;
    let g = Group::Objects;
    let good = |db: &mut Connection| {
        crawl_mode(db, g, 1, Some(root.path()), |_, n| {
            Ok(page(n, 1, json!([item("1")])))
        })
    };
    let first = good(&mut db)?;
    due(&db)?;
    assert_eq!(good(&mut db)?["status"], "not_due");
    let expire = |db: &Connection| -> Result<()> {
        due(db)?;
        db.execute(
            "UPDATE source_fetches SET finished_at=datetime('now','-2 days') WHERE status IN ('ok','unchanged')",
            [],
        )?;
        Ok(())
    };
    expire(&db)?;
    let again = good(&mut db)?;
    assert_eq!(again["archive_created"], false, "{again}");
    assert_eq!(again["status"], "unchanged");
    assert_eq!(first["archive"], again["archive"]);
    for case in 0..6 {
        expire(&db)?;
        let result = crawl_mode(&mut db, g, 1, Some(root.path()), |_, n| {
            Ok(page(n, 2, json!([item("new")])))
        })?;
        assert_eq!(result["status"], "partial");
        if case == 0 {
            db.execute("UPDATE discos_archive_stage SET payload=x'00'", [])?;
        }
        let r = crawl_mode(&mut db, g, 1, Some(root.path()), |_, n| {
            let mut row = item(if case == 1 { "new" } else { "2" });
            if case == 2 {
                row["type"] = json!("launches")
            }
            if case == 3 {
                row["relationships"] = json!({"payload":{"value":"<OcM>"}})
            }
            if case == 5 {
                let body = serde_json::to_vec(
                    &json!({"data":[row],"meta":{"pagination":{"currentPage":n,"totalPages":2}},"links":{"next":"more"}}),
                )?;
                return Ok(Reply::Page(body, 50));
            }
            Ok(page(if case == 4 { 3 } else { n }, 2, json!([row])))
        })?;
        assert_eq!(r["status"], "failed", "{r}");
        assert_eq!(
            db.query_row("SELECT count(*) FROM discos_archive_stage", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        assert_eq!(
            db.query_row("SELECT discos_id FROM discos_objects", [], |r| r
                .get::<_, String>(0))?,
            "1"
        );
    }
    expire(&db)?;
    db.execute_batch("CREATE TRIGGER failure BEFORE UPDATE OF sha256 ON source_fetches BEGIN SELECT RAISE(ABORT,'rollback'); END;")?;
    let other = tempfile::tempdir()?;
    assert_eq!(
        crawl_mode(&mut db, g, 1, Some(other.path()), |_, n| Ok(page(
            n,
            1,
            json!([item("2")])
        )))?["status"],
        "failed"
    );
    assert!(crate::archive_capture::latest(&other.path().join(g.id()), None, "json")?.is_none());
    let file = first["archive"].as_str().unwrap();
    std::fs::write(file, b"{\"data\":[]}")?;
    assert!(archive::verify(root.path(), &[g], None).is_err());
    Ok(())
}

#[test]
fn archive_verification_checks_contents_even_with_correct_hash() -> Result<()> {
    let root = tempfile::tempdir()?;
    let group = Group::Orbits;
    let dir = root.path().join(group.id()).join("2026-01-01");
    std::fs::create_dir_all(&dir)?;
    let a = json!({"type":"destination-orbit","id":"a","attributes":{}});
    let b = json!({"type":"initial-orbit","id":"b","attributes":{}});
    for doc in [
        json!({"data":[a]}),
        json!({"data":[b,a,a]}),
        json!({"data":[a,b],"links":{"next":"more"}}),
        json!({"data":[a,b,{"type":"object","id":"bad","attributes":{}}]}),
        json!({"data":[a,b,{"type":"initial-orbit","id":"bad","attributes":{"custom":["Traj_Ref_Frame"]}}]}),
    ] {
        let raw = serde_json::to_vec(&doc)?;
        let hash = format!("{:x}", Sha256::digest(&raw));
        let file = dir.join(format!("000001-{}.json", &hash[..12]));
        std::fs::write(&file, raw)?;
        assert_eq!(
            crate::archive_capture::latest(&root.path().join(group.id()), None, "json")?.as_ref(),
            Some(&file)
        );
        assert!(archive::verify(root.path(), &[group], None).is_err());
        std::fs::remove_file(file)?;
    }
    Ok(())
}
#[test]
fn archive_expired_cursor_restarts_and_preserves_unprojected_records() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    let g = Group::Objects;
    let first = crawl_mode(&mut db, g, 1, Some(root.path()), |_, n| {
        Ok(page(n, 2, json!([item("old")])))
    })?;
    assert_eq!(first["status"], "partial");
    db.execute(
        "UPDATE discos_work SET cursor=json_set(cursor,'$.opened',0)",
        [],
    )?;
    let next = crawl_mode(&mut db, g, 1, Some(root.path()), |_, n| {
        assert_eq!(n, 1);
        Ok(page(
            n,
            1,
            json!([item("new"),{"id":"other","attributes":{"name":"anonymous"}}]),
        ))
    })?;
    assert_eq!(next["processed"], 2, "{next}");
    assert_eq!(next["unlinked"], 1);
    assert_eq!(next["received"], 2);
    assert_eq!(
        archive::verify(root.path(), &[g], None)?["rows"][g.id()]["rows"],
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM source_fetches WHERE status='aborted'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}

#[test]
fn old_checkpoint_and_unknown_keys_remain_distinct() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let root = tempfile::tempdir()?;
    let g = Group::Objects;
    let first = crawl(&mut db, g, 1, |_, n| Ok(page(n, 2, json!([item("a")]))))?;
    assert_eq!(first["status"], "partial");
    assert!(!db.table_exists(None, "catalogue_input_audit")?);
    db.execute(
        "UPDATE discos_work SET cursor=json_remove(cursor,'$.audit')",
        [],
    )?;
    let end = crawl(&mut db, g, 1, |_, n| {
        Ok(page(
            n,
            2,
            json!([{"id":"b","attributes":{"satno":124,"privateFutureField":"privateValue"}}]),
        ))
    })?;
    assert_eq!(end["status"], "ok");
    let read = |db: &Connection| -> Result<Value> {
        Ok(crate::field_audit::report(db, root.path())?["latest_input"]["discos-objects"].clone())
    };
    let partial = read(&db)?;
    assert_eq!(partial["state"], "partial");
    assert_eq!(partial["input"]["rows"], 1);
    assert_eq!(partial["projected_rows"], 2);
    assert_eq!(
        partial["input"]["unknown_sha256"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert!(!partial.to_string().contains("private"));
    due(&db)?;
    let failed = crawl(&mut db, g, 1, |_, n| {
        Ok(page(n, 1, json!([item("dup"), item("dup")])))
    })?;
    assert_eq!(failed["status"], "failed");
    assert_eq!(read(&db)?, partial);
    due(&db)?;
    let next = crawl(&mut db, g, 1, |_, n| {
        Ok(page(
            n,
            1,
            json!([item("c"),{"id":"d","attributes":{"satno":124}}]),
        ))
    })?;
    assert_eq!(next["status"], "ok");
    assert_eq!(read(&db)?["state"], "same_batch");
    assert_eq!(
        db.query_row("SELECT count(*) FROM catalogue_input_audit", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    db.execute(
        "UPDATE discos_objects SET updated_at='later' WHERE discos_id='d'",
        [],
    )?;
    let stale = read(&db)?;
    assert_eq!(stale["state"], "stale");
    assert!(stale["projected_nonempty"].is_null());
    Ok(())
}
