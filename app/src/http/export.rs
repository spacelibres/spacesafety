//! Public page downloads. Only explicitly projected fields may reach the client.
use super::*;
use rusqlite::params;
type Columns = &'static [(&'static str, &'static str)];
const OBJECTS: Columns = &[
    ("id", "id"),
    ("object_name", "objectName"),
    ("norad_id", "noradId"),
    ("operator", "operatorName"),
    ("object_class", "objectClass"),
    ("country", "country"),
    ("cospar_id", "cosparId"),
    ("mass_kg", "massKg"),
    ("hard_body_radius_km", "hardBodyRadius"),
    ("alive", "alive"),
    ("maneuverable", "maneuverability"),
];
const CATALOGUE: Columns = &[
    ("norad_id", "noradId"),
    ("name", "name"),
    ("cospar_id", "cosparId"),
    ("object_class", "objectClass"),
    ("country", "country"),
    ("constellation", "constellation"),
    ("regime", "regime"),
    ("purpose_group", "purposeGroup"),
    ("inclination_deg", "inclinationDeg"),
    ("mass_kg", "massKg"),
    ("hard_body_radius_m", "hardBodyRadiusM"),
    ("decay_date", "decayDate"),
];
const CONJUNCTIONS: Columns = &[
    ("cdm_id", "cdmId"),
    ("created_at", "createdIso"),
    ("tca", "tcaIso"),
    ("probability_of_collision", "pc"),
    ("miss_distance_km", "minRangeKm"),
    ("message_count", "messageCount"),
    ("object1_norad", "object1Norad"),
    ("object1_name", "object1Name"),
    ("object2_norad", "object2Norad"),
    ("object2_name", "object2Name"),
    ("tca_in_future", "tcaInFuture"),
];

pub(super) struct Download<'a> {
    columns: &'a [(&'a str, &'a str)],
    body: Format,
    returned: usize,
}
enum Format {
    Json(Bounded),
    Csv(Box<csv::Writer<Bounded>>),
}
fn too_large() -> Failure {
    Failure(
        413,
        "payload_too_large",
        "narrow the export filters".into(),
        json!({"max_response_bytes":MAX_BODY}),
    )
}
fn csv_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s)
            if s.trim_start().starts_with(['=', '+', '-', '@'])
                || s.starts_with(['\t', '\r', '\n']) =>
        {
            format!("'{s}")
        }
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
        _ => v.to_string(),
    }
}
impl<'a> Download<'a> {
    pub(super) fn new(columns: &'a [(&'a str, &'a str)], json: bool) -> Self {
        let body = if json {
            Format::Json(Bounded(br#"{"result":["#.to_vec()))
        } else {
            let header = format!(
                "\u{feff}{}\r\n",
                columns.iter().map(|c| c.0).collect::<Vec<_>>().join(",")
            )
            .into_bytes();
            Format::Csv(Box::new(
                csv::WriterBuilder::new()
                    .terminator(csv::Terminator::CRLF)
                    .from_writer(Bounded(header)),
            ))
        };
        Self {
            columns,
            body,
            returned: 0,
        }
    }
    pub(super) fn push(&mut self, mut row: Value) -> Api<()> {
        match &mut self.body {
            Format::Json(writer) => {
                if self.returned > 0 {
                    std::io::Write::write_all(writer, b",").map_err(|_| too_large())?
                }
                serde_json::to_writer(writer, &row).map_err(|_| too_large())?;
            }
            Format::Csv(writer) => {
                if let Some(m) = row["hardBodyRadius"].as_f64() {
                    row["hardBodyRadius"] = json!(m / 1000.)
                }
                writer
                    .write_record(self.columns.iter().map(|(_, key)| csv_cell(&row[*key])))
                    .map_err(|_| too_large())?;
            }
        }
        self.returned += 1;
        Ok(())
    }
    pub(super) fn finish(self, what: &str, now: &str, matched: Option<usize>) -> Api<Reply> {
        let (ext, mime, body) = match self.body {
            Format::Json(Bounded(mut body)) => {
                let totals = if let Some(n) = matched {
                    format!(r#""matched":{n},"returned":{}"#, self.returned)
                } else {
                    format!(r#""count":{}"#, self.returned)
                };
                let tail = format!(r#"],"what":"{what}","exported_at":"{now}",{totals}}}"#);
                if body.len() + tail.len() > MAX_BODY {
                    return Err(too_large());
                }
                body.extend_from_slice(tail.as_bytes());
                ("json", "application/json", body)
            }
            Format::Csv(writer) => (
                "csv",
                "text/csv; charset=utf-8",
                writer.into_inner().map_err(|_| too_large())?.0,
            ),
        };
        let stamp = now[..19].replace(['T', ':'], "-");
        let file = format!("{what}-{stamp}.{ext}");
        let mut response = Response::builder().header("content-type", mime).header(
            "content-disposition",
            format!("attachment; filename=\"{file}\"; filename*=UTF-8''{file}"),
        );
        if let Some(n) = matched {
            response = response
                .header("x-matched-rows", n)
                .header("x-returned-rows", self.returned)
        }
        response
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| Failure::internal())
    }
}
struct Bounded(Vec<u8>);
impl std::io::Write for Bounded {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if b.len() > MAX_BODY - self.0.len() {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn download(uri: &hyper::Uri) -> Api<Reply> {
    let mut db = database(false)?;
    let tx = db.transaction()?;
    let reply = render(&tx, uri)?;
    tx.commit()?;
    Ok(reply)
}
fn render(db: &Connection, uri: &hyper::Uri) -> Api<Reply> {
    let query = lists::Query::parse(uri.query().unwrap_or_default())?.0;
    let get = |k: &str| query.get(k).map(String::as_str);
    let json = match get("format").unwrap_or("csv") {
        "csv" => false,
        "json" => true,
        _ => return Err(lists::bad("format")),
    };
    let what = get("what").unwrap_or("objects");
    let columns = match what {
        "objects" => OBJECTS,
        "catalogue" => CATALOGUE,
        "conjunctions" => CONJUNCTIONS,
        _ => return Err(lists::bad("what")),
    };
    let now = store::now_ms()
        .and_then(|ms| store::utc(db, ms))
        .map_err(|_| Failure::internal())?;
    let mut out = Download::new(columns, json);
    let matched = if what == "conjunctions" {
        conjunctions(db, &mut out, &now, get("upcoming") == Some("1"))?;
        None
    } else {
        let norad = get("norad")
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(lists::bad("norad"));
                }
                s.parse::<i64>().map_err(|_| lists::bad("norad"))
            })
            .transpose()?;
        let name = get(if what == "objects" { "name" } else { "q" })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{s}%"));
        if what == "catalogue" {
            Some(catalogue::export_rows(
                db,
                &mut out,
                norad,
                name.as_deref(),
            )?)
        } else {
            let alive = get("alive")
                .map(str::parse::<bool>)
                .transpose()
                .map_err(|_| lists::bad("alive"))?;
            objects(db, &mut out, alive, norad, name.as_deref())?;
            None
        }
    };
    out.finish(what, &now, matched)
}
fn objects(
    db: &Connection,
    out: &mut Download,
    alive: Option<bool>,
    norad: Option<i64>,
    name: Option<&str>,
) -> Api<()> {
    let (fields, join) = if db.table_exists(None, "master_object")? {
        (
            "m.cospar_id AS cosparId,m.object_class AS objectClass,m.country,m.mass_kg AS massKg,
          m.cross_section_avg_m2 AS crossSectionM2,m.manufacturer",
            "LEFT JOIN master_object m ON m.norad_id=o.norad_id",
        )
    } else {
        (
            "NULL AS cosparId,NULL AS objectClass,NULL AS country,NULL AS massKg,NULL AS crossSectionM2,NULL AS manufacturer",
            "",
        )
    };
    let mut stmt=db.prepare(&format!("SELECT o.id,o.operator_id AS operatorId,coalesce(op.name,'UNKNOWN') AS operatorName,
        o.object_name AS objectName,o.norad_id AS noradId,o.hard_body_radius AS hardBodyRadius,o.maneuverability,o.alive,
        {fields} FROM objects o LEFT JOIN operators op ON op.id=o.operator_id {join}
        WHERE (?1 IS NULL OR o.alive=?1) AND (?2 IS NULL OR o.norad_id=?2) AND (?3 IS NULL OR o.object_name LIKE ?3)
        ORDER BY o.object_name ASC NULLS LAST,o.id LIMIT 50000"))?;
    for row in stmt.query_map(params![alive, norad, name], lists::project)? {
        out.push(row?)?
    }
    Ok(())
}
fn unknown(name: &Value) -> bool {
    let s = name.as_str().unwrap_or_default().trim();
    s.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("unknown"))
        && s.as_bytes()
            .get(7)
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
}
fn conjunctions(db: &Connection, out: &mut Download, now: &str, upcoming: bool) -> Api<()> {
    if !db.table_exists(None, "space_track_cdm_public")? {
        return Err(Failure(
            503,
            "service_unavailable",
            "published CDM data unavailable".into(),
            json!({}),
        ));
    }
    let raw = env::var("SPACE_SAFETY_RISK_THRESHOLDS").unwrap_or_default();
    let mut values = raw
        .split(',')
        .map(|s| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    let high = values.next().flatten().unwrap_or(1e-4);
    let medium = values.next().flatten().unwrap_or(1e-5);
    let mut stmt=db.prepare(&format!("{} SELECT cdm_id AS cdmId,created AS createdIso,tca AS tcaIso,
        min_range_km AS minRangeKm,pc,message_count AS messageCount,
        sat1_norad AS object1Norad,sat1_name AS object1Name,sat1_object_type AS object1Type,sat1_rcs AS object1Rcs,
        sat2_norad AS object2Norad,sat2_name AS object2Name,sat2_object_type AS object2Type,sat2_rcs AS object2Rcs
        FROM ranked JOIN space_track_cdm_public USING(cdm_id) WHERE rn=1 AND (?2=0 OR tca>=?1)
        ORDER BY (tca>=?1) DESC,pc DESC NULLS LAST,tca,cdm_id LIMIT 50000",conjunctions::PUBLIC_CLUSTERS))?;
    for row in stmt.query_map(params![now, upcoming], lists::project)? {
        let mut v = row?;
        if v["object1Norad"].as_i64() > v["object2Norad"].as_i64() {
            for suffix in ["Norad", "Name", "Type", "Rcs"] {
                let a = format!("object1{suffix}");
                let b = format!("object2{suffix}");
                let first = v[&a].take();
                v[&a] = v[&b].take();
                v[&b] = first;
            }
        }
        v["object1Uncatalogued"] = json!(unknown(&v["object1Name"]));
        v["object2Uncatalogued"] = json!(unknown(&v["object2Name"]));
        v["tcaInFuture"] = json!(v["tcaIso"].as_str().is_some_and(|s| s >= now));
        v["band"] = json!(match v["pc"].as_f64() {
            None => "unknown",
            Some(p) if p >= high => "high",
            Some(p) if p >= medium => "medium",
            _ => "low",
        });
        out.push(v)?;
    }
    Ok(())
}
#[test]
fn response_budget() {
    let mut writer = Bounded(Vec::new());
    assert!(std::io::Write::write_all(&mut writer, &vec![0; MAX_BODY + 1]).is_err());
    assert!(writer.0.is_empty());
}
#[test]
#[ignore = "requires local public data"]
fn observed_exports() {
    use hyper::body::Body;
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let id = tx
        .query_row(
            "SELECT norad FROM public_index ORDER BY norad LIMIT 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let single = format!("catalogue&norad={id}");
    for query in [
        "objects",
        "catalogue",
        "catalogue&q=ONEWEB",
        &single,
        "conjunctions",
    ] {
        for format in ["json", "csv"] {
            let uri = format!("/api/export?what={query}&format={format}")
                .parse()
                .unwrap();
            let response = render(&tx, &uri).unwrap();
            let bytes = response.body().size_hint().exact().unwrap();
            assert!(bytes > 0 && bytes <= MAX_BODY as u64);
            let matched = response.headers().get("x-matched-rows");
            eprintln!("{query} {format} {bytes} bytes, matched {matched:?}");
            if query == "catalogue" {
                assert_eq!(response.headers()["x-returned-rows"], "1000");
            }
            if query == single {
                assert_eq!(matched.unwrap(), "1");
            }
        }
    }
}
#[test]
fn object_limit_and_missing_master() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE operators(id,name);
        CREATE TABLE objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive);
        WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i<50001)
        INSERT INTO objects SELECT i,'a','same',NULL,2,1,1 FROM ids;").unwrap();
    let mut out = Download::new(OBJECTS, false);
    objects(&db, &mut out, None, None, None).unwrap();
    assert_eq!(out.returned, 50000);
}
#[test]
#[ignore = "requires local snapshot, optionally SS_TEST_LEGACY_EXPORT=1 for the migration baseline"]
fn check_download_rows() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let bytes = |query: &str| {
        let uri = format!("/api/export?{query}").parse().unwrap();
        let reply = render(&tx, &uri).unwrap();
        runtime
            .block_on(reply.into_body().collect())
            .unwrap()
            .to_bytes()
    };
    let compare = env::var("SS_TEST_LEGACY_EXPORT").as_deref() == Ok("1");
    for what in [
        "objects",
        "objects&alive=true",
        "conjunctions",
        "conjunctions&upcoming=1",
    ] {
        let query = format!("format=json&what={what}");
        let data: Value = serde_json::from_slice(&bytes(&query)).unwrap();
        let rows = data["result"].as_array().unwrap();
        assert_eq!(data["count"], rows.len());
        if compare {
            let mut response = ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .new_agent()
                .get(format!("http://127.0.0.1:3000/api/export?{query}"))
                .call()
                .unwrap();
            let old: Value = serde_json::from_slice(
                &response
                    .body_mut()
                    .with_config()
                    .limit(MAX_BODY as u64)
                    .read_to_vec()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(data["what"], old["what"]);
            assert_eq!(data["count"], old["count"]);
            for (i, row) in rows.iter().enumerate() {
                let original = &old["result"][i];
                assert_eq!(
                    row.as_object().unwrap().len(),
                    original.as_object().unwrap().len()
                );
                for (key, value) in row.as_object().unwrap() {
                    let prev = original.get(key).unwrap();
                    assert!(
                        prev == value || (prev.is_number() && prev.as_f64() == value.as_f64()),
                        "{what} row {i} field {key}"
                    );
                }
            }
            eprintln!("matched {what}: {} rows", rows.len());
        }
        if what == "objects" {
            let csv = bytes("what=objects");
            let mut reader = csv::Reader::from_reader(&csv[..]);
            assert_eq!(
                reader.headers().unwrap().get(8),
                Some("hard_body_radius_km")
            );
            let mut count = 0;
            for record in reader.records() {
                let km = record.unwrap()[8].parse::<f64>().unwrap();
                assert!(
                    (km * 1000. - rows[count]["hardBodyRadius"].as_f64().unwrap()).abs() < 1e-9
                );
                count += 1;
            }
            assert_eq!(count, rows.len());
        }
    }
}
