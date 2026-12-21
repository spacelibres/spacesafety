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
    let id = percent_decode_str(id)
        .decode_utf8()
        .map_err(|_| Failure::bad("invalid id"))?;
    if id.is_empty() || id.len() > 256 || id.contains(['/', '\0']) {
        return Err(Failure::bad("invalid id"));
    }
    let id = id.as_ref();
    if v2 {
        return match parts.as_slice() {
            ["event", _] => conjunctions::history(db, id, true),
            _ => Err(Failure::missing("route not found".into())),
        };
    }
    match parts.as_slice() {
        ["trajectory", _, "screening"] => screening::progress(db, id, owner),
        ["event", _, "cdms"] => conjunctions::history(db, id, false),
        ["cdm", _, "metadata"] => conjunctions::metadata(db, id, owner),
        ["cdm", _] => conjunctions::file(db, id, owner, uri),
        [kind @ ("operator" | "object"), _] | [kind @ "trajectory", _, "metadata"] => {
            lists::detail(db, kind, id, owner)
        }
        ["trajectory", _] => original(db, owner, id, uri.query().unwrap_or_default()),
        _ => Err(Failure::missing("route not found".into())),
    }
}

pub(super) fn safe(s: &str) -> String {
    s.replace(
        |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'),
        "_",
    )
}

fn original(db: &Connection, owner: &str, id: &str, query: &str) -> Api<Reply> {
    for item in query.split('&') {
        let (k, v) = item.split_once('=').unwrap_or((item, ""));
        if percent_decode_str(k).decode_utf8_lossy() == "reference_frame"
            && percent_decode_str(v).decode_utf8_lossy() != "original"
        {
            return Err(Failure(
                400,
                "bad_request",
                "this endpoint currently supports reference_frame=original".into(),
                json!({"parameter":"reference_frame"}),
            ));
        }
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
    if size > MAX_BODY as i64 {
        return Err(Failure::large(Some(size as u64)));
    }
    let raw: Vec<u8> = db.query_row(
        "SELECT CAST(file_text AS BLOB) FROM trajectory_files WHERE trajectory_id=?1",
        [id],
        |r| r.get(0),
    )?;

    Response::builder()
        .header("content-type", "text/plain; charset=utf-8")
        .header(
            "content-disposition",
            format!("inline; filename=\"{}.{}\"", safe(id), safe(&format)),
        )
        .header("x-trajectory-format", format)
        .header("x-screened-status", status)
        .header("x-reference-frame", "original")
        .body(Full::new(Bytes::from(raw)))
        .map_err(|_| Failure::internal())
}

pub(super) fn post(fp: &str, owner: &str, body: Bytes) -> Api<Reply> {
    let v: Value = serde_json::from_slice(&body)
        .map_err(|_| Failure::bad("request body is not valid JSON"))?;
    drop(body);
    let mut db = database(true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if principal(&tx, fp)? != owner {
        return Err(Failure::forbidden("credential changed"));
    }
    let id = store::uuid(&tx).map_err(|_| Failure::internal())?;
    let now = store::now_ms().map_err(|_| Failure::internal())?;
    let upload = Upload::parse(owner, &v).map_err(|e| Failure::bad(&e.to_string()))?;
    let receipt=upload.submit_in(&tx,Some(&id),now).map_err(|e|{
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
    if receipt["without_usable_covariance"].as_i64().unwrap_or(0) > 0 {
        h.insert("x-validation-warnings", 1u64.into());
    }
    tx.commit()?;
    Ok(res)
}
