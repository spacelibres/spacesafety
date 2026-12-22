use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../../public.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO ct_satcat(norad,intl,name,kind,launch) VALUES
(1,'2025-001A','<ship>','PAY','2025-01-01'),
(2,'2025-001BBB','stage','R/B','2025-01-01'),
(3,'2025-001C','fragment','DEB','2025-01-01'),
(4,'2024-333A','other','PAY','2024-12-31'),
(5,'2025-003A','future','PAY','2099-01-01'),
(6,'2025-000A','bad','PAY','2025-01-01'),
(7,'2025-002X!','bad','PAY','2025-01-01'),
(8,NULL,'missing','PAY','2025-01-02');
CREATE TABLE keeptrack_upcoming_launch(id,name,net,vehicle,pad,status);
INSERT INTO keeptrack_upcoming_launch VALUES(1,'<plan>','2099-01-01T00:00:00Z','X','P','future'),(2,'expired','2000-01-01',NULL,NULL,NULL),(3,'pending',NULL,NULL,NULL,NULL);
CREATE TABLE keeptrack_launch_stat(kind,key1,key2,launches,successes,failures);
INSERT INTO keeptrack_launch_stat VALUES('year','2024',NULL,0,NULL,0),('vehicle','2023','VehicleA',2,1,1);
CREATE TABLE space_track_boxscore(country,orbital_total,decayed_total,country_total);
INSERT INTO space_track_boxscore VALUES('ALL',3,2,5),('EX',3,2,5);
CREATE TABLE discos_fragmentation(discos_id,epoch,event_type,altitude_km,latitude_deg,longitude_deg,comment);
INSERT INTO discos_fragmentation VALUES('abc','2021-08-09','breakup',0,0,0,'<script>'),('def',NULL,NULL,77,NULL,NULL,NULL),('ghi',NULL,'x',1,95,0,NULL);PRAGMA query_only=ON;").unwrap();
    db
}
#[test]
fn members_and_search() {
    let db = fixture();
    let args = Words::new();
    for q in ["stage", "2", "2025-001", "2025-001C"] {
        let a = Words::from([("q".into(), q.into())]);
        let p = Page::parse("/launches", &a, "").unwrap();
        let html = p.render(&db).unwrap();
        let label = match q {
            "2025-001" => "&lt;ship&gt;",
            "2025-001C" => "fragment",
            _ => "stage",
        };
        assert!(
            html.contains("2025-001")
                && html.contains(&format!("<small>{label}</small>"))
                && html.contains("目标数 3")
        );
        assert!(!html.contains("/launches/2024-333") && !html.contains("KeepTrack"));
    }
    let html = Page::parse("/launches", &args, "")
        .unwrap()
        .render(&db)
        .unwrap();
    assert_eq!(html.matches("href=\"/launches/").count(), 2);
    let html = Page::parse("/launches/2025-001", &args, "")
        .unwrap()
        .render(&db)
        .unwrap();
    assert_eq!(html.matches("href=\"/catalogue?q=").count(), 3);
    assert!(code("/launches/2025-001/extra").is_none());
    assert!(matches!(
        Page::parse("/launches/2025-002", &args, "")
            .unwrap()
            .render(&db),
        Err(Failure(404, ..))
    ));
    let a = Words::from([("year".into(), "2024".into())]);
    let year = Page::parse("/launches", &a, "")
        .unwrap()
        .render(&db)
        .unwrap();
    assert!(!year.contains("/launches/2025-001") && year.contains("other"));
}
#[test]
fn independent_feeds() {
    let db = fixture();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/launches", &args, "").unwrap();
        let h = p.workspace(&db, "mine").unwrap();
        assert!(
            h.contains("&lt;plan&gt;")
                && h.contains("pending")
                && !h.contains("expired")
                && !h.contains("<script>")
        );
        assert_eq!(h.matches(">ALL<").count(), 1);
        assert!(
            h.contains("VehicleA")
                && h.contains(">—<")
                && h.contains(">0<")
                && h.contains("2021-08-09<")
        );
        assert!(h.contains(&format!("{}<strong>1</strong>", p.t("launch.positions"))));
    }
}
#[test]
#[ignore = "requires local SATCAT"]
fn actual_launch_groups() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let (groups, n): (i64, i64) = tx
        .query_row(
            &format!("SELECT count(DISTINCT code),count(*) FROM ({MEMBERS})"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let (prefix,count):(String,i64)=tx.query_row("SELECT substr(intl,1,8),count(*) FROM ct_satcat WHERE substr(intl,1,8)=(SELECT substr(intl,1,8) FROM ct_satcat WHERE norad=25544) GROUP BY 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    eprintln!("SATCAT {groups} groups / {n} members, ISS {prefix} / {count}");
    let a = Words::from([("q".into(), "25544".into())]);
    let html = Page::parse("/launches", &a, "")
        .unwrap()
        .render(&tx)
        .unwrap();
    assert!(
        html.contains(&format!("/launches/{prefix}")) && html.contains(&format!("目标数 {count}"))
    );
    assert!(groups > 0 && n > groups);
    let args = Words::new();
    let reports = Page::parse("/launches", &args, "")
        .unwrap()
        .workspace(&tx, "fixture")
        .unwrap();
    assert!(reports.contains("ESA DISCOS") && !reports.contains("<script"));
    let mut q=tx.prepare(&format!("SELECT norad,intl,launch FROM ct_satcat WHERE norad NOT IN (SELECT norad FROM ({MEMBERS})) LIMIT 3")).unwrap();
    for row in q
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .unwrap()
    {
        eprintln!("excluded {:?}", row.unwrap())
    }
    for table in [
        "keeptrack_upcoming_launch",
        "keeptrack_launch_stat",
        "space_track_boxscore",
        "discos_fragmentation",
    ] {
        if tx.table_exists(None, table).unwrap() {
            let n: i64 = tx
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            eprintln!("{table} rows={n}")
        }
    }
}
