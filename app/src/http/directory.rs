//! Directory writes share the trajectory endpoint's two credential checks.
//! Only a pinned, enrolled TLS leaf can use bootstrap privileges.
use super::*;
use rusqlite::{OptionalExtension, Transaction, params};

pub(super) fn admin_fingerprint(write: bool) -> Result<Option<String>> {
    if !write || env::var("SPACE_SAFETY_ADMIN").as_deref() != Ok("1") {
        return Ok(None);
    }
    let fp = env::var("SPACE_SAFETY_ADMIN_FINGERPRINT").unwrap_or_default();
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("SPACE_SAFETY_ADMIN=1 requires a 64-hex SPACE_SAFETY_ADMIN_FINGERPRINT".into());
    }
    Ok(Some(fp.to_ascii_lowercase()))
}

pub(super) enum Mutation {
    Choice,
    Trajectory,
    Operator(Option<String>),
    Object(Option<String>),
}
impl Mutation {
    pub fn parse(method: Method, path: &str) -> Api<Self> {
        let id = |s: &str| routes::decode_id(s).map(|v| Some(v.into_owned()));
        let parts: Vec<_> = path.split('/').collect();
        match (method, parts.as_slice()) {
            (Method::PATCH, ["", "api", "v1", "catalogue", "choice"]) => Ok(Self::Choice),
            (Method::POST, ["", "api", "v1", "trajectory"]) => Ok(Self::Trajectory),
            (Method::POST, ["", "api", "v1", "operator"]) => Ok(Self::Operator(None)),
            (Method::PATCH, ["", "api", "v1", "operator", raw]) => Ok(Self::Operator(id(raw)?)),
            (Method::POST, ["", "api", "v1", "object"]) => Ok(Self::Object(None)),
            (Method::PUT | Method::PATCH, ["", "api", "v1", "object", raw]) => {
                Ok(Self::Object(id(raw)?))
            }
            _ => Err(Failure(
                405,
                "method_not_allowed",
                "method not allowed".into(),
                json!({}),
            )),
        }
    }
    pub fn authorize(&self, db: &Connection, owner: &str, admin: bool) -> Api<()> {
        match self {
            Self::Operator(None) if !admin => {
                return Err(Failure::forbidden(
                    "only system administrators may create operators",
                ));
            }
            Self::Operator(Some(id)) => {
                if !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM operators WHERE id=?1)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(Failure::missing(format!("operator {id} not found")));
                }
                if id != owner && !admin {
                    return Err(Failure::forbidden(
                        "operators may only modify their own record",
                    ));
                }
            }
            Self::Object(Some(id)) => {
                let actual: String = db
                    .query_row("SELECT operator_id FROM objects WHERE id=?1", [id], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .ok_or_else(|| Failure::missing(format!("object {id} not found")))?;
                if actual != owner {
                    return Err(Failure::forbidden(
                        "objects may only be modified by their owner",
                    ));
                }
            }
            _ => (),
        }
        Ok(())
    }
}

fn created(kind: &str, id: &str) -> Api<Reply> {
    let mut res = json_reply(201, json!(id));
    res.headers_mut().insert(
        "location",
        format!("/api/v1/{kind}/{id}")
            .parse()
            .map_err(|_| Failure::internal())?,
    );
    Ok(res)
}
fn stamp(tx: &Transaction<'_>) -> Api<String> {
    store::now_ms()
        .and_then(|ms| store::utc(tx, ms))
        .map_err(|_| Failure::internal())
}
fn integer(v: &Value) -> Option<i64> {
    v.as_f64()
        .filter(|x| x.fract() == 0. && x.abs() <= 9_007_199_254_740_991.)
        .map(|x| x as i64)
}
fn issue(field: &str, reason: &str) -> Value {
    json!({"field":field,"reason":reason})
}
fn invalid(kind: &str, fields: Vec<Value>) -> Failure {
    Failure(
        400,
        "bad_request",
        format!("invalid {kind} payload"),
        json!({"fields":fields}),
    )
}
fn bad(field: &str, message: &str) -> Failure {
    Failure(400, "bad_request", message.into(), json!({"field":field}))
}

pub(super) fn operator(
    tx: &Transaction<'_>,
    id: Option<&str>,
    admin: bool,
    v: &Value,
) -> Api<Reply> {
    let name = v["name"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let email = v["email"].as_str();
    let phone = v["phone"].as_str();
    let cap = integer(&v["max_objects"]).filter(|n| *n >= 0);
    let now = stamp(tx)?;
    if let Some(id) = id {
        if v.get("max_objects").is_some() {
            if !admin {
                return Err(Failure::forbidden(
                    "max_objects may only be changed by an administrator",
                ));
            }
            if cap.is_none() {
                return Err(bad(
                    "max_objects",
                    "max_objects must be a non-negative integer",
                ));
            }
        }
        if name.is_none() && email.is_none() && phone.is_none() && cap.is_none() {
            return Err(Failure::bad("no updatable fields supplied"));
        }
        tx.execute("UPDATE operators SET name=coalesce(?2,name),email=coalesce(?3,email),
            phone=coalesce(?4,phone),max_objects=coalesce(?5,max_objects),updated_at=?6 WHERE id=?1",
            params![id,name,email,phone,cap,now])?;
        lists::detail(tx, "operator", id, id)
    } else {
        let mut fields = vec![];
        if name.is_none() {
            fields.push(issue("name", "required non-empty string"));
        }
        if cap.is_none() {
            fields.push(issue("max_objects", "required non-negative integer"));
        }
        if !fields.is_empty() {
            return Err(invalid("operator", fields));
        }
        let id = store::uuid(tx).map_err(|_| Failure::internal())?;
        tx.execute(
            "INSERT INTO operators(id,name,email,phone,max_objects,created_at,updated_at)
            VALUES(?1,?2,?3,?4,?5,?6,?6)",
            params![id, name, email, phone, cap, now],
        )?;
        created("operator", &id)
    }
}

struct ObjectFields<'a> {
    name: Option<&'a str>,
    norad: Option<Option<i64>>,
    radius_m: Option<f64>,
    maneuverable: Option<bool>,
    alive: Option<bool>,
}
impl<'a> ObjectFields<'a> {
    fn parse(v: &'a Value, create: bool) -> Api<Self> {
        let mut fields = vec![];
        let name = v["object_name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if create || v.get("object_name").is_some() {
            match name {
                None => fields.push(issue("object_name", "required non-empty string")),
                Some(s) if s.encode_utf16().count() > 256 || s.chars().any(char::is_control) => {
                    fields.push(issue(
                        "object_name",
                        "must be at most 256 characters without control characters",
                    ))
                }
                _ => (),
            }
        }
        let radius_m = v["hard_body_radius"]
            .as_f64()
            .filter(|r| *r > 0. && *r <= 512.);
        if (create || v.get("hard_body_radius").is_some()) && radius_m.is_none() {
            fields.push(issue(
                "hard_body_radius",
                "must be a positive number <= 512 m",
            ));
        }
        let maneuverable = v["maneuverability"].as_bool();
        if (create || v.get("maneuverability").is_some()) && maneuverable.is_none() {
            fields.push(issue("maneuverability", "must be a boolean"));
        }
        let alive = v["alive"].as_bool();
        if v.get("alive").is_some() && alive.is_none() {
            fields.push(issue("alive", "must be a boolean"));
        }
        let norad = v.get("norad_id").map(|n| {
            let value = integer(n);
            if !n.is_null() && value.is_none() {
                fields.push(issue("norad_id", "must be an integer or null"));
            }
            value
        });
        if !fields.is_empty() {
            return Err(invalid("object", fields));
        }
        if name.is_none()
            && norad.is_none()
            && radius_m.is_none()
            && maneuverable.is_none()
            && alive.is_none()
        {
            return Err(Failure::bad("no updatable fields supplied"));
        }
        Ok(Self {
            name,
            norad,
            radius_m,
            maneuverable,
            alive,
        })
    }
}

pub(super) fn object(tx: &Transaction<'_>, id: Option<&str>, owner: &str, v: &Value) -> Api<Reply> {
    if let Some(op) = v.get("operator_id") {
        let supplied = op
            .as_str()
            .ok_or_else(|| bad("operator_id", "operator_id must be a string"))?;
        if supplied != owner {
            return Err(Failure::forbidden(
                "objects must belong to your own operator",
            ));
        }
    }
    let fields = ObjectFields::parse(v, id.is_none())?;
    if id.is_none() {
        let (cap, count): (i64, i64) = tx.query_row(
            "SELECT max_objects,(SELECT count(*) FROM objects WHERE operator_id=?1)
            FROM operators WHERE id=?1",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count >= cap {
            return Err(Failure(
                403,
                "forbidden",
                format!("operator has reached its object limit ({cap})"),
                json!({"max_objects":cap}),
            ));
        }
    }
    if let Some(name) = fields.name {
        // SQLite NOCASE only handles ASCII. Compare one name at a time within this operator.
        let key = name.to_lowercase();
        let mut stmt = tx.prepare(
            "SELECT object_name FROM objects WHERE operator_id=?1 AND (?2 IS NULL OR id<>?2)",
        )?;
        let mut rows = stmt.query(params![owner, id])?;
        while let Some(row) = rows.next()? {
            if row.get::<_, String>(0)?.to_lowercase() == key {
                return Err(bad(
                    "object_name",
                    "object_name already in use by this operator",
                ));
            }
        }
    }
    let now = stamp(tx)?;
    if let Some(id) = id {
        tx.execute("UPDATE objects SET object_name=coalesce(?3,object_name),
            norad_id=CASE WHEN ?4 THEN ?5 ELSE norad_id END,hard_body_radius=coalesce(?6,hard_body_radius),
            maneuverability=coalesce(?7,maneuverability),alive=coalesce(?8,alive),updated_at=?9
            WHERE id=?1 AND operator_id=?2",params![id,owner,fields.name,fields.norad.is_some(),
                fields.norad.flatten(),fields.radius_m,fields.maneuverable,fields.alive,now])?;
        lists::detail(tx, "object", id, owner)
    } else {
        let id = store::uuid(tx).map_err(|_| Failure::internal())?;
        tx.execute("INSERT INTO objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive,created_at,updated_at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",params![id,owner,fields.name,fields.norad.flatten(),
                fields.radius_m,fields.maneuverable,fields.alive.unwrap_or(true),now])?;
        created("object", &id)
    }
}
