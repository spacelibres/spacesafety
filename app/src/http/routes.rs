use super::*;
use crate::feeds::upload::Upload;
use percent_encoding::percent_decode_str;
use rusqlite::{OptionalExtension, TransactionBehavior};

pub(super) fn get(
    db: &Connection,
    owner: &str,
    uri: &hyper::Uri,
    pages: &paging::Tokens,
) -> Api<Reply> {
    if lists::handles(uri.path()) {
        return lists::get(db, owner, uri, pages);
    }
    if conjunctions::is_stream(uri.path()) {
        return conjunctions::list(db, owner, uri, pages);
    }
    let v2 = uri.path().starts_with("/api/v2/");
    let path = uri
        .path()
        .strip_prefix(if v2 { "/api/v2/" } else { "/api/v1/" })
        .ok_or_else(|| Failure::missing("route not found".into()))?;
    let parts: Vec<_> = path.split('/').collect();
    let Some(id) = parts.get(1) else {
        return Err(Failure::missing("route not found".into()));
    };
    let id = decode_id(id)?;
    let id = id.as_ref();
    if v2 {
        return match parts.as_slice() {
            ["event", _] => conjunctions::history(db, id, true),
            _ => Err(Failure::missing("route not found".into())),
        };
    }
    match parts.as_slice() {
        ["catalogue", "export"] => export::authenticated_catalogue(db, uri),
        ["catalogue", _, "evidence"] => catalogue::evidence::get(db, id, uri.query()),
        ["catalogue", _] => catalogue::get(db, id),
        ["trajectory", _, "screening"] => screening::progress(db, id, owner),
        ["event", _, "cdms"] => conjunctions::history(db, id, false),
        ["cdm", _, "metadata"] => conjunctions::metadata(db, id, owner),
        ["cdm", _] => conjunctions::file(db, id, owner, uri),
        [kind @ ("operator" | "object"), _] | [kind @ "trajectory", _, "metadata"] => {
            lists::detail(db, kind, id, owner)
        }
        ["trajectory", _] => trajectory(db, owner, id, uri.query().unwrap_or_default()),
        _ => Err(Failure::missing("route not found".into())),
    }
}

pub(super) fn decode_id(raw: &str) -> Api<std::borrow::Cow<'_, str>> {
    let id = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| Failure::bad("invalid id"))?;
    if id.is_empty() || id.len() > 256 || id.contains(['/', '\0']) {
        return Err(Failure::bad("invalid id"));
    }
    Ok(id)
}

pub(super) fn safe(s: &str) -> String {
    s.replace(
        |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'),
        "_",
    )
}

fn trajectory(db: &Connection, owner: &str, id: &str, query: &str) -> Api<Reply> {
    let q = lists::Query::parse(query)?;
    let frame =
        q.0.get("reference_frame")
            .map(String::as_str)
            .unwrap_or("original");
    if !matches!(frame, "original" | "eme2000" | "itrf") {
        return Err(Failure(
            400,
            "bad_request",
            "reference_frame must be one of original, itrf, eme2000".into(),
            json!({"parameter":"reference_frame"}),
        ));
    }
    let (optical,private,format,status):(bool,bool,String,String)=db.query_row(
        "SELECT state_source='spacex_optical',upload_type='hypothetical' AND operator_id<>?2,file_format,screened_status FROM trajectories WHERE id=?1",
        [id,owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or_else(||Failure::missing(format!("trajectory {id} not found")))?;
    if optical {
        return Err(Failure::forbidden(
            "spacex_optical trajectory contents are not available; query the CDMs instead",
        ));
    }
    if private {
        return Err(Failure::forbidden(
            "hypothetical trajectories are only visible to their submitter",
        ));
    }
    let size: i64 = db
        .query_row(
            "SELECT length(CAST(file_text AS BLOB)) FROM trajectory_files WHERE trajectory_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Failure::missing("trajectory file is missing".into()))?;
    let limit = if frame == "original" {
        MAX_BODY
    } else {
        4 * 1024 * 1024
    };
    if size > limit as i64 {
        return Err(Failure(
            413,
            "payload_too_large",
            "trajectory exceeds file limit".into(),
            json!({"max_bytes":limit,"received_bytes":size}),
        ));
    }
    let raw: Vec<u8> = db.query_row(
        "SELECT CAST(file_text AS BLOB) FROM trajectory_files WHERE trajectory_id=?1",
        [id],
        |r| r.get(0),
    )?;

    let mut builder = Response::builder();
    let (raw, format) = if frame == "original" {
        (raw, format)
    } else {
        let name: String = db.query_row(
            "SELECT coalesce(o.object_name,'UNKNOWN') FROM trajectories t
            LEFT JOIN objects o ON o.id=t.object_id WHERE t.id=?1",
            [id],
            |r| r.get(0),
        )?;
        let text =
            std::str::from_utf8(&raw).map_err(|_| Failure::bad("trajectory is not UTF-8"))?;
        let export=crate::feeds::oem::render(db,&format,text,&name,frame=="itrf")
            .map_err(|_|Failure(400,"bad_request",
            "cannot convert trajectory; check source format, covariance epochs and observed EOP coverage".into(),json!({"parameter":"reference_frame"})))?;
        if export.body.len() > MAX_BODY {
            return Err(Failure::large(Some(export.body.len() as u64)));
        }
        builder = builder.header("x-covariance-omitted", export.omitted.to_string());
        if export.used_eop {
            let sha: String = db.query_row(
                "SELECT sha256 FROM environment_snapshot WHERE source='CelesTrak EOP CSV'",
                [],
                |r| r.get(0),
            )?;
            builder = builder.header("x-eop-sha256", sha);
        }
        (export.body.into_bytes(), "oem".into())
    };
    builder
        .header("content-type", "text/plain; charset=utf-8")
        .header(
            "content-disposition",
            format!("inline; filename=\"{}.{}\"", safe(id), safe(&format)),
        )
        .header("x-trajectory-format", format)
        .header("x-screened-status", status)
        .header("x-reference-frame", frame)
        .body(Full::new(Bytes::from(raw)))
        .map_err(|_| Failure::internal())
}

pub(super) fn write(
    fp: &str,
    owner: &str,
    body: Bytes,
    op: directory::Mutation,
    admin: bool,
) -> Api<Reply> {
    let v: Value = serde_json::from_slice(&body)
        .map_err(|_| Failure::bad("request body is not valid JSON"))?;
    drop(body);
    let mut db = database(true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if principal(&tx, fp)? != owner {
        return Err(Failure::forbidden("credential changed"));
    }
    op.authorize(&tx, owner, admin)?;
    let res = match op {
        directory::Mutation::Choice => catalogue::patch(&tx, &v)?,
        directory::Mutation::Trajectory => upload(&tx, owner, &v)?,
        directory::Mutation::Operator(id) => directory::operator(&tx, id.as_deref(), admin, &v)?,
        directory::Mutation::Object(id) => directory::object(&tx, id.as_deref(), owner, &v)?,
    };
    tx.commit()?;
    Ok(res)
}

fn upload(tx: &rusqlite::Transaction<'_>, owner: &str, v: &Value) -> Api<Reply> {
    let id = store::uuid(tx).map_err(|_| Failure::internal())?;
    let now = store::now_ms().map_err(|_| Failure::internal())?;
    let upload = Upload::parse(owner, v).map_err(|e| Failure::bad(&e.to_string()))?;
    let receipt=upload.submit_in(tx,Some(&id),now).map_err(|e|{
        if e.is::<rusqlite::Error>(){return Failure::internal()}
        let msg=e.to_string();
        match msg.as_str(){
            "object not found"=>Failure::missing(format!("object {} not found",v["object_id"].as_str().unwrap_or_default())),
            "operator does not own object"=>Failure::forbidden("trajectories may only be uploaded for your own objects"),
            "OCM storage disabled"=>Failure(400,"bad_request",msg,json!({"fields":[{"field":"file","reason":"OCM uploads are disabled. Use CCSDS OEM or Modified ITC."}]})),
            "invalid catalog partner"|"upload ID conflict"|"invalid sequence"=>Failure::internal(),
            _=>Failure(400,"bad_request","trajectory failed validation".into(),json!({"fields":[{"field":"file","reason":msg}]}))
        }
    })?;
    let mut res = json_reply(201, json!({"id":id}));
    let h = res.headers_mut();
    h.insert(
        "location",
        format!("/api/v1/trajectory/{id}").parse().unwrap(),
    );
    h.insert(
        "x-screening-jobs-queued",
        receipt["queued"]
            .as_u64()
            .ok_or_else(Failure::internal)?
            .into(),
    );
    if let Some(n) = receipt["preliminary_only"].as_u64().filter(|n| *n > 0) {
        h.insert("x-screening-preliminary-only", n.into());
    }
    if receipt["without_usable_covariance"].as_i64().unwrap_or(0) > 0 {
        h.insert("x-validation-warnings", 1u64.into());
    }
    Ok(res)
}
