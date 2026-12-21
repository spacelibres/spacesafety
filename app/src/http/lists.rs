//! Public projections are explicit. Only bound values come from request parameters.
use super::*;
use paging::{Page, SIZE, Tokens};
use rusqlite::{
    params_from_iter,
    types::{Value as Sql, ValueRef},
};
use std::collections::BTreeMap;

const OPERATORS: &str =
    "id,name,coalesce(email,'') AS email,coalesce(phone,'') AS phone,max_objects";
const OBJECTS: &str = "id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive";
const TRACKS: &str = "id,object_id,operator_id,upload_type,state_source,screened_status,screened_at,uploaded_at,created_at,start_at,end_at,auto_relinquish_pc_threshold";
const CDMS:&str="id,event_id,created_at AS creation_time,is_active,
    object1_id,object1_name,coalesce(object1_maneuverable,0) AS object1_maneuverable,operator1_id,operator1_name,
    object2_id,object2_name,coalesce(object2_maneuverable,0) AS object2_maneuverable,operator2_id,operator2_name,
    probability_of_collision,tca_gps_nanos,trajectory1_id,trajectory1_source,trajectory1_created_at,trajectory2_id,trajectory2_source,trajectory2_created_at";

fn private_path(path: &str) -> Option<&str> {
    path.strip_prefix("/api/v2/trajectory/")?
        .strip_suffix("/cdms")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}
pub(super) fn is_stream(path: &str) -> bool {
    matches!(path, "/api/v1/trajectory" | "/api/v2/cdm" | "/api/v2/cdms")
        || private_path(path).is_some()
}
pub(super) fn handles(path: &str) -> bool {
    is_stream(path) || matches!(path, "/api/v1/operator" | "/api/v1/object")
}
fn decode(s: &str) -> Api<String> {
    percent_encoding::percent_decode_str(s)
        .decode_utf8()
        .map(|v| v.into_owned())
        .map_err(|_| Failure::bad("invalid UTF-8 in query"))
}
pub(super) struct Query(pub(super) BTreeMap<String, String>);
impl Query {
    pub(super) fn parse(raw: &str) -> Api<Self> {
        let mut map = BTreeMap::new();
        for pair in raw.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            map.entry(decode(&k.replace('+', " "))?)
                .or_insert(decode(&v.replace('+', " "))?);
        }
        Ok(Self(map))
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str).filter(|s| !s.is_empty())
    }
    fn integer(&self, k: &str) -> Api<Option<i64>> {
        self.get(k)
            .map(|s| s.parse().map_err(|_| bad(k)))
            .transpose()
    }
    fn boolean(&self, k: &str) -> Api<Option<bool>> {
        self.get(k)
            .map(|s| s.parse().map_err(|_| bad(k)))
            .transpose()
    }
}
pub(super) fn bad(k: &str) -> Failure {
    Failure(
        400,
        "bad_request",
        format!("invalid {k}"),
        json!({"parameter":k}),
    )
}

#[derive(Default)]
struct Filters {
    clauses: Vec<&'static str>,
    args: Vec<Sql>,
    keys: BTreeMap<&'static str, String>,
}
impl Filters {
    fn test(&mut self, sql: &'static str, value: impl Into<Sql>) {
        self.clauses.push(sql);
        self.args.push(value.into());
    }
    fn text(&mut self, q: &Query, key: &'static str, sql: &'static str) {
        if let Some(v) = q.get(key) {
            self.keys.insert(key, json!(v).to_string());
            self.test(sql, v.to_owned());
        }
    }
    fn key(&self) -> String {
        self.keys
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&")
    }
    fn select(&self, columns: &str, table: &str, tail: &str) -> String {
        let condition = if self.clauses.is_empty() {
            "1".to_owned()
        } else {
            self.clauses.join(" AND ")
        };
        format!("SELECT {columns} FROM {table} WHERE {condition} {tail}")
    }
    fn trajectory(&mut self, q: &Query, owner: &str) -> Api<()> {
        if let Some(v) = q.get("upload_type")
            && !matches!(v, "hypothetical" | "candidate" | "definitive")
        {
            return Err(bad("upload_type"));
        }
        if let Some(v) = q.get("state_source")
            && !matches!(v, "operator_ephemeris" | "spacex_optical")
        {
            return Err(bad("state_source"));
        }
        self.test(
            "(upload_type<>'hypothetical' OR operator_id=?)",
            owner.to_owned(),
        );
        for (name, sql) in [
            ("object_id", "object_id=?"),
            ("operator_id", "operator_id=?"),
            ("upload_type", "upload_type=?"),
            ("state_source", "state_source=?"),
            ("min_update_time", "uploaded_at>=?"),
        ] {
            self.text(q, name, sql);
        }
        if q.get("state_source").is_none() {
            self.clauses.push("state_source='operator_ephemeris'");
        }
        Ok(())
    }
    fn cdms(&mut self, q: &Query) -> Api<bool> {
        if ["operator1_id", "object1_id", "trajectory_id"]
            .iter()
            .all(|k| q.get(k).is_none())
        {
            return Err(Failure::bad(
                "at least one of operator1_id, trajectory_id, or object1_id is required",
            ));
        }
        if let Some(format) = q.get("format") {
            if !matches!(format, "json" | "kvn") {
                return Err(bad("format"));
            }
            self.keys.insert("format", json!(format).to_string());
        }
        for k in ["only_active", "include_cdm_file", "exclude_self_on_self"] {
            if let Some(v) = q.boolean(k)? {
                self.keys.insert(k, v.to_string());
            }
        }
        self.clauses.push("is_hypothetical=0");
        if q.boolean("only_active")? == Some(true) {
            self.clauses.push("is_active=1");
        }
        for (first, second, either, both) in [
            (
                "operator1_id",
                "operator2_id",
                "(operator1_id=? OR operator2_id=?)",
                "((operator1_id=? AND operator2_id=?) OR (operator2_id=? AND operator1_id=?))",
            ),
            (
                "object1_id",
                "object2_id",
                "(object1_id=? OR object2_id=?)",
                "((object1_id=? AND object2_id=?) OR (object2_id=? AND object1_id=?))",
            ),
        ] {
            let Some(a) = q.get(first) else {
                if q.get(second).is_some() {
                    return Err(bad(second));
                }
                continue;
            };
            self.keys.insert(first, json!(a).to_string());
            if let Some(b) = q.get(second) {
                self.keys.insert(second, json!(b).to_string());
                self.clauses.push(both);
                self.args.extend([a, b, a, b].map(|v| Sql::Text(v.into())));
            } else {
                self.test(either, a.to_owned());
                self.args.push(Sql::Text(a.into()));
                if first == "operator1_id" && q.boolean("exclude_self_on_self")? == Some(true) {
                    self.clauses.push("operator1_id<>operator2_id");
                }
            }
        }
        if let Some(id) = q.get("trajectory_id") {
            self.by_track(id);
        }
        if q.get("trajectory2_source").is_some() && q.get("trajectory1_source").is_none() {
            return Err(bad("trajectory2_source"));
        }
        self.text(q, "trajectory1_source", "trajectory1_source=?");
        self.text(q, "trajectory2_source", "trajectory2_source=?");
        self.text(q, "min_creation_time", "created_at>=?");
        if let Some(raw) = q.get("pc_min") {
            let pc = raw
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=1.0).contains(v))
                .ok_or_else(|| bad("pc_min"))?;
            self.keys.insert(
                "pc_min",
                if pc == 0. {
                    "0".into()
                } else if pc < 1e-6 {
                    format!("{pc:e}")
                } else {
                    pc.to_string()
                },
            );
            self.test("probability_of_collision>=?", pc);
        }
        for (k, sql) in [
            ("tca_min", "CAST(tca_gps_nanos AS INTEGER)>=?"),
            ("tca_max", "CAST(tca_gps_nanos AS INTEGER)<=?"),
        ] {
            if let Some(v) = q.integer(k)? {
                self.keys.insert(k, v.to_string());
                self.test(sql, v);
            }
        }
        Ok(q.boolean("include_cdm_file")? == Some(true))
    }
    fn by_track(&mut self, id: &str) {
        self.keys.insert("trajectory_id", json!(id).to_string());
        self.test("(trajectory1_id=? OR trajectory2_id=?)", id.to_owned());
        self.args.push(Sql::Text(id.into()));
    }
}

pub(super) fn project(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut data = serde_json::Map::new();
    for (i, name) in row.as_ref().column_names().into_iter().enumerate() {
        let v = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n)
                if matches!(
                    name,
                    "alive"
                        | "maneuverability"
                        | "is_active"
                        | "object1_maneuverable"
                        | "object2_maneuverable"
                ) =>
            {
                Value::Bool(n != 0)
            }
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(x) => json!(x),
            _ => Value::String(row.get(i)?),
        };
        data.insert(name.to_owned(), v);
    }
    Ok(Value::Object(data))
}
pub(super) fn detail(db: &Connection, kind: &str, id: &str, owner: &str) -> Api<Reply> {
    let (columns, table) = match kind {
        "object" => (OBJECTS, "objects"),
        "operator" => (OPERATORS, "operators"),
        _ => (TRACKS, "trajectories"),
    };
    let mut f = Filters::default();
    f.test("id=?", id.to_owned());
    if table == "trajectories" {
        f.test(
            "(upload_type<>'hypothetical' OR operator_id=?)",
            owner.to_owned(),
        );
    }
    use rusqlite::OptionalExtension;
    let v = db
        .query_row(
            &f.select(columns, table, ""),
            params_from_iter(f.args),
            project,
        )
        .optional()?
        .ok_or_else(|| Failure::missing(format!("{kind} {id} not found")))?;
    Ok(json_reply(200, v))
}

pub(super) fn response(body: Vec<u8>) -> Api<Reply> {
    Response::builder()
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| Failure::internal())
}
pub(super) fn append(out: &mut Vec<u8>, v: &Value, comma: bool) -> Api<()> {
    if comma {
        out.push(b',');
    }
    serde_json::to_writer(&mut *out, v).map_err(|_| Failure::internal())?;
    if out.len() > MAX_BODY {
        return Err(Failure::large(Some(out.len() as u64)));
    }
    Ok(())
}
fn directory(db: &Connection, path: &str, q: &Query) -> Api<Reply> {
    let mut f = Filters::default();
    let sql = if path == "/api/v1/operator" {
        f.select(OPERATORS, "operators", "ORDER BY name,id")
    } else {
        let limit = q.integer("limit")?;
        let offset = q.integer("offset")?.unwrap_or(0);
        if limit.is_some_and(|n| !(1..=50000).contains(&n)) {
            return Err(bad("limit"));
        }
        if offset < 0 {
            return Err(bad("offset"));
        }
        f.text(q, "operator_id", "operator_id=?");
        f.text(q, "object_name", "object_name=? COLLATE NOCASE");
        if let Some(n) = q.integer("norad_id")? {
            f.test("norad_id=?", n);
        }
        f.args
            .extend([limit.unwrap_or(-1), offset].map(Sql::Integer));
        f.select(
            OBJECTS,
            "objects",
            "ORDER BY object_name,id LIMIT ? OFFSET ?",
        )
    };
    let mut stmt = db.prepare(&sql)?;
    let mut body = vec![b'['];
    for (i, row) in stmt
        .query_map(params_from_iter(f.args), project)?
        .enumerate()
    {
        append(&mut body, &row?, i != 0)?;
    }
    body.push(b']');
    response(body)
}
pub(super) fn get(db: &Connection, owner: &str, uri: &hyper::Uri, pages: &Tokens) -> Api<Reply> {
    let path = uri.path();
    let q = Query::parse(uri.query().unwrap_or_default())?;
    if !is_stream(path) {
        return directory(db, path, &q);
    }
    let mut f = Filters::default();
    let (stream, columns) = if path == "/api/v1/trajectory" {
        f.trajectory(&q, owner)?;
        ("trajectories", TRACKS.to_owned())
    } else if let Some(raw) = private_path(path) {
        let id = decode(raw)?;
        let visible:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM trajectories WHERE id=?1 AND (upload_type<>'hypothetical' OR operator_id=?2))",[id.as_str(),owner],|r|r.get(0))?;
        if !visible {
            return Err(Failure::missing(format!("trajectory {id} not found")));
        }
        f.by_track(&id);
        f.test("(is_hypothetical=0 OR operator1_id=?)", owner.to_owned());
        ("trajectory_cdms", CDMS.to_owned())
    } else {
        let with_file = f.cdms(&q)?;
        (
            "cdms",
            if with_file {
                format!("{CDMS},file_json AS file")
            } else {
                CDMS.to_owned()
            },
        )
    };
    let (table, time, sort) = if stream == "trajectories" {
        (
            "trajectories",
            "uploaded_at",
            "ORDER BY uploaded_at,id LIMIT 1001",
        )
    } else {
        ("cdms", "creation_time", "ORDER BY created_at,id LIMIT 1001")
    };
    pages.with(db, |book| {
        let page = Page::read(
            db,
            book,
            stream,
            owner,
            &f.key(),
            q.get("token"),
            store::now_ms().map_err(|_| Failure::internal())?,
        )?;
        f.test("seq>?", page.after);
        f.test("seq<=?", page.until);
        if let Some((at, id)) = &page.edge {
            f.test(
                if stream == "trajectories" {
                    "(uploaded_at,id)>(?,?)"
                } else {
                    "(created_at,id)>(?,?)"
                },
                at.clone(),
            );
            f.args.push(Sql::Text(id.clone()));
        }
        let mut stmt = db.prepare(&f.select(&columns, table, sort))?;
        let mut rows = stmt.query(params_from_iter(f.args))?;
        let mut body = br#"{"result":["#.to_vec();
        let mut edge = None;
        for i in 0..SIZE {
            let Some(row) = rows.next()? else { break };
            let value = project(row)?;
            append(&mut body, &value, i > 0)?;
            if i + 1 == SIZE && rows.next()?.is_some() {
                edge = Some((
                    value[time]
                        .as_str()
                        .ok_or_else(Failure::internal)?
                        .to_owned(),
                    value["id"]
                        .as_str()
                        .ok_or_else(Failure::internal)?
                        .to_owned(),
                ));
            }
        }
        drop(rows);
        let token = page.issue(
            book,
            edge.as_ref().map(|(at, id)| (at.as_str(), id.as_str())),
            pages.in_memory(),
        )?;
        body.extend_from_slice(format!("],\"token\":\"{token}\"}}").as_bytes());
        response(body)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires local ITC observations"]
    async fn observed_pages() {
        let mut db = database(false).unwrap();
        let tx = db.transaction().unwrap();
        let operator:String=tx.query_row("SELECT operator_id FROM trajectories WHERE id IN (SELECT trajectory_id FROM itc_origins) LIMIT 1",[],|r|r.get(0)).unwrap();
        let count = |sql: &str| {
            tx.query_row(sql, [&operator], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let objects = count("SELECT count(*) FROM objects WHERE operator_id=?1");
        let expected = count(
            "SELECT count(*) FROM trajectories WHERE operator_id=?1 AND state_source='operator_ephemeris'",
        );
        let pages = Tokens::new(false).unwrap();
        let read = async |path: String| {
            let uri = path.parse().unwrap();
            let body = get(&tx, &operator, &uri, &pages)
                .unwrap()
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes();
            serde_json::from_slice::<Value>(&body).unwrap()
        };
        let directory = read(format!("/api/v1/object?operator_id={operator}")).await;
        assert_eq!(directory.as_array().unwrap().len() as i64, objects);
        let mut url = format!("/api/v1/trajectory?operator_id={operator}");
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = read(url).await;
            let rows = page["result"].as_array().unwrap();
            if rows.is_empty() {
                break;
            }
            for row in rows {
                assert_eq!(row["operator_id"], operator);
                assert!(seen.insert(row["id"].as_str().unwrap().to_owned()));
            }
            url = format!(
                "/api/v1/trajectory?operator_id={operator}&token={}",
                page["token"].as_str().unwrap()
            );
        }
        assert_eq!(seen.len() as i64, expected);
        println!("read-only snapshot: {objects} objects, {expected} operator trajectories");
    }
}
