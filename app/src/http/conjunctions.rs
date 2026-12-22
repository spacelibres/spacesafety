//! Legacy operator feeds use sequence order. Public messages have no operator claim.
use super::*;
use lists::{Query, append, project, response};
use paging::{Page, SIZE, Tokens};
use rusqlite::{OptionalExtension, params};

const META: &str = "id,event_id,created_at,probability_of_collision,tca_gps_nanos AS tca,trajectory1_id,trajectory2_id";
const VISIBLE: &str = "id=?1 AND (is_hypothetical=0 OR operator1_id=?2)";

pub(super) fn is_stream(path: &str) -> bool {
    matches!(path, "/api/v1/cdm" | "/api/v1/event")
}
pub(super) fn list(db: &Connection, owner: &str, uri: &hyper::Uri, pages: &Tokens) -> Api<Reply> {
    let q = Query::parse(uri.query().unwrap_or_default())?;
    let now = store::now_ms().map_err(|_| Failure::internal())?;
    let (stream, sql) = if uri.path() == "/api/v1/event" {
        ("events","SELECT rowid AS cursor,id,object1_id,object1_name,operator1_id,object2_id,object2_name,operator2_id,
            first_cdm_tca_gps_nanos,creation_time AS created_at,updated_time AS updated_at FROM events
            WHERE rowid>?1 AND (operator1_id=?2 OR operator2_id=?2) ORDER BY rowid LIMIT ?3".to_owned())
    } else {
        match q.0.get("source").map(String::as_str) {
            Some("public") => return published(db, now),
            None | Some("operator") => (),
            Some(s) => {
                return Err(Failure(
                    400,
                    "invalid_source",
                    format!(
                        "unknown source \"{s}\"; expected \"operator\" (default) or \"public\""
                    ),
                    json!({"parameter":"source"}),
                ));
            }
        }
        (
            "cdms",
            format!(
                "SELECT seq AS cursor,{META},is_active FROM cdms
            WHERE seq>?1 AND (operator1_id=?2 OR operator2_id=?2) AND is_hypothetical=0
            AND trajectory1_source='operator_ephemeris' AND trajectory2_source='operator_ephemeris'
            ORDER BY seq,id LIMIT ?3"
            ),
        )
    };
    let filter = format!(
        "endpoint={}&operator={}",
        json!(&uri.path()[5..]),
        json!(owner)
    );
    pages.with(db, |book| {
        let mut page = Page::read(
            db,
            book,
            stream,
            owner,
            &filter,
            q.0.get("token").map(String::as_str),
            now,
        )?;
        // Empty pages retain the caller's position even if other operators have newer records.
        page.until = page.after;
        let mut stmt = db.prepare(&sql)?;
        let mut body = br#"{"result":["#.to_vec();
        for (i, row) in stmt
            .query_map(params![page.after, owner, SIZE as i64], project)?
            .enumerate()
        {
            let mut item = row?;
            page.until = item["cursor"].as_i64().ok_or_else(Failure::internal)?;
            item.as_object_mut().unwrap().remove("cursor");
            append(&mut body, &item, i != 0)?;
        }
        let token = page.issue(book, None, pages.in_memory())?;
        body.extend_from_slice(format!("],\"token\":\"{token}\"}}").as_bytes());
        response(body)
    })
}

// Keep the sorting windows narrow. Fetch both object descriptions only for the winning message.
// Integer milliseconds avoid rounding a gap of exactly 60 seconds above the boundary.
pub(super) const PUBLIC_CLUSTERS:&str="WITH pairs AS (
        SELECT cdm_id,created,min(sat1_norad,sat2_norad) lo,max(sat1_norad,sat2_norad) hi,
        round((julianday(tca)-2440587.5)*86400000) t_ms FROM space_track_cdm_public
    ), gaps AS (
        SELECT *,t_ms-lag(t_ms) OVER (PARTITION BY lo,hi ORDER BY t_ms,cdm_id) gap FROM pairs
    ), clusters AS (
        SELECT *,sum(lo IS NULL OR hi IS NULL OR gap IS NULL OR gap>60000) OVER
        (PARTITION BY lo,hi ORDER BY t_ms,cdm_id ROWS UNBOUNDED PRECEDING) cluster FROM gaps
    ), ranked AS (
        SELECT cdm_id,lo,hi,cluster,count(*) OVER (PARTITION BY lo,hi,cluster) message_count,
        row_number() OVER (PARTITION BY lo,hi,cluster ORDER BY created DESC,cdm_id DESC) rn FROM clusters
    )";
fn published(db: &Connection, now: i64) -> Api<Reply> {
    let utc = store::utc(db, now).map_err(|_| Failure::internal())?;
    let mut stmt=db.prepare(&format!("{PUBLIC_CLUSTERS} SELECT cdm_id AS id,created AS created_at,tca,pc AS probability_of_collision,min_range_km AS miss_distance_km,
        message_count,sat1_norad,sat1_name,sat1_object_type,sat2_norad,sat2_name,sat2_object_type,tca>=?1 AS is_active
        FROM ranked JOIN space_track_cdm_public USING(cdm_id) WHERE rn=1
        ORDER BY is_active DESC,pc DESC NULLS LAST,tca,cdm_id LIMIT 500"))?;
    let mut body = br#"{"result":["#.to_vec();
    for (i, row) in stmt.query_map([utc], project)?.enumerate() {
        let mut item = row?;
        let map = item.as_object_mut().unwrap();
        let mut object = |n| {
            json!({"norad_id":map.remove(&format!("sat{n}_norad")),
            "name":map.remove(&format!("sat{n}_name")),"type":map.remove(&format!("sat{n}_object_type"))})
        };
        let (mut a, mut b) = (object(1), object(2));
        if a["norad_id"].as_i64() > b["norad_id"].as_i64() {
            std::mem::swap(&mut a, &mut b);
        }
        item["object1"] = a;
        item["object2"] = b;
        item["source"] = json!("space-track-public-cdm");
        for key in ["event_id", "operator1_id", "operator2_id"] {
            item[key] = Value::Null;
        }
        append(&mut body, &item, i != 0)?;
    }
    body.extend_from_slice(br#"],"token":null}"#);
    response(body)
}

pub(super) fn history(db: &Connection, id: &str, full: bool) -> Api<Reply> {
    let event=db.query_row("SELECT id,object1_id,object1_name,object1_maneuverable,operator1_id,operator1_name,
        object2_id,object2_name,object2_maneuverable,operator2_id,operator2_name,
        claim_status_operator1,claim_status_operator2,last_status_update_operator1 AS last_status_update_time_operator1,
        last_status_update_operator2 AS last_status_update_time_operator2,first_cdm_tca_gps_nanos,creation_time,updated_time
        FROM events WHERE id=?1",[id],project).optional()?.ok_or_else(||Failure::missing(format!("event {id} not found")))?;
    let mut body = Vec::new();
    let (columns, limit) = if full {
        append(&mut body, &event, false)?;
        body.pop();
        body.extend_from_slice(br#","cdms":"#);
        ("id,created_at,is_active,probability_of_collision,tca_gps_nanos,
            trajectory1_id,trajectory1_source,trajectory1_created_at,trajectory2_id,trajectory2_source,
            trajectory2_created_at,file_json AS file".to_owned(),-1)
    } else {
        (format!("{META},is_active"), SIZE as i64)
    };
    let mut stmt=db.prepare(&format!("SELECT {columns} FROM cdms WHERE event_id=?1 AND is_hypothetical=0 ORDER BY seq,id LIMIT ?2"))?;
    body.push(b'[');
    for (i, row) in stmt.query_map(params![id, limit], project)?.enumerate() {
        append(&mut body, &row?, i != 0)?;
    }
    body.push(b']');
    if full {
        body.push(b'}');
    }
    response(body)
}

pub(super) fn metadata(db: &Connection, id: &str, owner: &str) -> Api<Reply> {
    let item = db
        .query_row(
            &format!("SELECT {META} FROM cdms WHERE {VISIBLE}"),
            [id, owner],
            project,
        )
        .optional()?
        .ok_or_else(|| Failure::missing(format!("cdm {id} not found")))?;
    Ok(json_reply(200, item))
}

pub(super) fn file(db: &Connection, id: &str, owner: &str, uri: &hyper::Uri) -> Api<Reply> {
    let q = Query::parse(uri.query().unwrap_or_default())?;
    let kvn = match q.0.get("format").map(String::as_str) {
        None | Some("json") => false,
        Some("kvn") => true,
        _ => return Err(lists::bad("format")),
    };
    let raw:Option<String>=db.query_row(&format!("SELECT CASE WHEN length(CAST(file_json AS BLOB))<=?3 THEN file_json END FROM cdms WHERE {VISIBLE}"),
        params![id,owner,MAX_BODY as i64],|r|r.get(0)).optional()?.ok_or_else(||Failure::missing(format!("cdm {id} not found")))?;
    let raw = raw.ok_or_else(|| Failure::large(None))?;
    let name = routes::safe(id);
    let (content, header, body) = if kvn {
        (
            "text/plain; charset=utf-8",
            format!("attachment; filename=\"{name}.cdm\""),
            kvn::render(&raw)?,
        )
    } else {
        (
            "application/json",
            format!("inline; filename=\"{name}.json\""),
            raw,
        )
    };
    Response::builder()
        .header("content-type", content)
        .header("content-disposition", header)
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| Failure::internal())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires local observation database"]
    async fn observed_conjunctions() {
        let mut db = database(false).unwrap();
        let tx = db.transaction().unwrap();
        let owner: String = tx
            .query_row("SELECT operator_id FROM trajectories LIMIT 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        let pages = Tokens::new(false).unwrap();
        for path in ["/api/v1/event", "/api/v1/cdm", "/api/v1/cdm?source=public"] {
            if path.contains('?') && !tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='space_track_cdm_public')",[],|r|r.get::<_,bool>(0)).unwrap(){
                println!("public feed table absent");
                continue;
            }
            let body = list(&tx, &owner, &path.parse().unwrap(), &pages)
                .unwrap()
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes();
            let value: Value = serde_json::from_slice(&body).unwrap();
            let rows = value["result"].as_array().unwrap();
            println!("{path} returned {} records", rows.len());
            if path.contains('?') {
                assert!(rows.len() <= 500 && value["token"].is_null());
                for row in rows {
                    let pc: Option<f64> = tx
                        .query_row(
                            "SELECT pc FROM space_track_cdm_public WHERE cdm_id=?1",
                            [row["id"].as_str().unwrap()],
                            |r| r.get(0),
                        )
                        .unwrap();
                    let expected: Value = serde_json::from_str(&json!(pc).to_string()).unwrap();
                    assert_eq!(row["probability_of_collision"], expected);
                }
            } else {
                assert!(rows.len() <= SIZE && value["token"].is_string());
            }
        }
    }
}
