use super::*;
use crate::feeds::upload::Upload;
use percent_encoding::percent_decode_str;
use rusqlite::{OptionalExtension, TransactionBehavior};

pub(super) fn get(db: &Connection, owner: &str, uri: &hyper::Uri) -> Api<Reply> {
    let path = uri
        .path()
        .strip_prefix("/api/v1/")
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
    let data=match parts.as_slice(){
        ["operator",_]=>db.query_row("SELECT name,coalesce(email,''),coalesce(phone,''),max_objects FROM operators WHERE id=?1",[id],|r|Ok(json!({
            "id":id,"name":r.get::<_,String>(0)?,"email":r.get::<_,String>(1)?,"phone":r.get::<_,String>(2)?,"max_objects":r.get::<_,i64>(3)?
        }))).optional()?,
        ["object",_]=>db.query_row("SELECT operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive FROM objects WHERE id=?1",[id],|r|Ok(json!({
            "id":id,"operator_id":r.get::<_,String>(0)?,"object_name":r.get::<_,String>(1)?,"norad_id":r.get::<_,Option<i64>>(2)?,
            "hard_body_radius":r.get::<_,f64>(3)?,"maneuverability":r.get::<_,bool>(4)?,"alive":r.get::<_,bool>(5)?
        }))).optional()?,
        ["trajectory",_,"metadata"]=>db.query_row("SELECT object_id,operator_id,upload_type,state_source,screened_status,screened_at,uploaded_at,created_at,start_at,end_at,auto_relinquish_pc_threshold
            FROM trajectories WHERE id=?1 AND (upload_type<>'hypothetical' OR operator_id=?2)",[id,owner],|r|Ok(json!({
            "id":id,"object_id":r.get::<_,String>(0)?,"operator_id":r.get::<_,String>(1)?,"upload_type":r.get::<_,String>(2)?,
            "state_source":r.get::<_,String>(3)?,"screened_status":r.get::<_,String>(4)?,"screened_at":r.get::<_,Option<String>>(5)?,
            "uploaded_at":r.get::<_,String>(6)?,"created_at":r.get::<_,String>(7)?,"start_at":r.get::<_,Option<String>>(8)?,
            "end_at":r.get::<_,Option<String>>(9)?,"auto_relinquish_pc_threshold":r.get::<_,Option<f64>>(10)?
        }))).optional()?,
        ["trajectory",_]=>return original(db,owner,id,uri.query().unwrap_or_default()),
        _=>return Err(Failure::missing("route not found".into()))
    };
    data.map(|v| json_reply(200, v))
        .ok_or_else(|| Failure::missing(format!("{} {id} not found", parts[0])))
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
    let safe = |s: &str| {
        s.replace(
            |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'),
            "_",
        )
    };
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
