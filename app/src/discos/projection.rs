use super::{Group, Result};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| text(v)?.parse().ok())
        .filter(|n| n.is_finite())
}
fn positive(v: &Value) -> Option<f64> {
    num(v).filter(|n| *n > 0.)
}
/// Missing or zero is provisional. Malformed identifiers abort the snapshot.
pub(crate) fn object_number(row: &Value) -> Result<Option<u32>> {
    if !row["attributes"].is_object()
        || forbidden(row)
        || row
            .get("type")
            .is_some_and(|v| !matches!(v.as_str(), Some("object" | "objects")))
    {
        return Err("invalid DISCOS object".into());
    }
    let number = &row["attributes"]["satno"];
    let raw = match number {
        Value::Null => return Ok(None),
        Value::String(s) if s.trim().is_empty() => return Ok(None),
        Value::String(s) if s.trim().bytes().all(|b| b.is_ascii_digit()) => {
            s.trim().parse::<u64>().ok()
        }
        Value::Number(n) => n.as_u64(),
        _ => None,
    };
    match raw {
        Some(0) => Ok(None),
        Some(n @ 1..=999_999_999) => Ok(Some(n as u32)),
        _ => Err("invalid DISCOS satellite number".into()),
    }
}

/// Unnumbered records must not mask a loss of previously numbered objects.
pub(crate) fn check_numbered(db: &rusqlite::Connection, next: i64) -> Result<()> {
    let old: i64 = db.query_row("SELECT count(norad_id) FROM main.discos_objects", [], |r| {
        r.get(0)
    })?;
    if next * 10 < old * 9 {
        return Err("unexpected numbered DISCOS shrinkage".into());
    }
    Ok(())
}

pub(crate) fn nonnegative_integer(value: &Value) -> Option<i64> {
    value.as_i64().filter(|n| *n >= 0)
}
fn object(a: &Value, id: Option<u32>) -> Value {
    json!({"satno":id,"cosparId":text(&a["cosparId"]),"name":text(&a["name"]),
        "objectClass":text(&a["objectClass"]),"mission":text(&a["mission"]),
        "active":a["active"].as_bool(),
        "cataloguedFragments":nonnegative_integer(&a["cataloguedFragments"]),
        "onOrbitCataloguedFragments":nonnegative_integer(&a["onOrbitCataloguedFragments"]),
        "vimpelId":nonnegative_integer(&a["vimpelId"]),
        "mass":positive(&a["mass"]),"shape":text(&a["shape"]),"width":positive(&a["width"]),
        "height":positive(&a["height"]),"depth":positive(&a["depth"]),"diameter":positive(&a["diameter"]),
        "span":positive(&a["span"]),"xSectMax":positive(&a["xSectMax"]),"xSectMin":num(&a["xSectMin"]).filter(|n|spacesafety::catalogue::fusion::valid_min_cross_section_m2(*n)),
        "xSectAvg":positive(&a["xSectAvg"]),"firstEpoch":text(&a["firstEpoch"]),"predDecayDate":text(&a["predDecayDate"])})
}
fn fragmentation(a: &Value, links: &Value) -> Value {
    let related = &links["objects"]["links"]["related"];
    let url = text(related)
        .or_else(|| text(&related["href"]))
        .filter(|s| s.starts_with("https://discosweb.esoc.esa.int/api/") || s.starts_with("/api/"));
    json!({"epoch":text(&a["epoch"]),"eventType":text(&a["eventType"]),
        "latitude":num(&a["latitude"]).filter(|n|n.abs()<=90.),"longitude":num(&a["longitude"]).filter(|n|n.abs()<=180.),
        "altitude":num(&a["altitude"]).filter(|n|*n>=0.),"comment":text(&a["comment"]),"objectsUrl":url,
        "memberCount":links["objects"]["data"].as_array().map_or(0,Vec::len)})
}
pub(crate) fn archive_fragment(row: Value, stmt: &mut rusqlite::Statement) -> Result<()> {
    let a = &row["attributes"];
    if !a.is_object()
        || forbidden(&row)
        || row["type"]
            .as_str()
            .is_some_and(|s| !matches!(s, "fragmentation" | "fragmentations"))
    {
        return Err("invalid fragmentation".into());
    }
    let id = text(&row["id"]).ok_or("missing fragmentation id")?;
    let fields = fragmentation(a, &row["relationships"]);
    stmt.execute(params![
        id,
        fields["epoch"].as_str(),
        fields["eventType"].as_str(),
        fields["latitude"].as_f64(),
        fields["longitude"].as_f64(),
        fields["altitude"].as_f64(),
        fields["comment"].as_str(),
        fields["objectsUrl"].as_str(),
        fields["memberCount"].as_i64()
    ])?;
    Ok(())
}
fn relation_ids(v: &Value) -> Value {
    let mut out = json!({});
    if let Some(map) = v.as_object() {
        for (key, rel) in map {
            let data = &rel["data"];
            if let Some(id) = text(&data["id"]) {
                out[key] = json!(id)
            } else if let Some(items) = data.as_array() {
                out[key] = json!(
                    items
                        .iter()
                        .filter_map(|item| text(&item["id"]))
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    out
}
pub(super) fn forbidden(v: &Value) -> bool {
    match v {
        Value::Object(map) => map.iter().any(|(k, v)| {
            crate::feeds::upload::reject_ocm(k).is_err()
                || matches!(
                    k.to_ascii_lowercase().as_str(),
                    "ocm" | "ephemeris" | "ephemerides" | "ccsds_ocm_vers"
                )
                || forbidden(v)
        }),
        Value::Array(a) => a.iter().any(forbidden),
        Value::String(s) => crate::feeds::upload::reject_ocm(s).is_err(),
        _ => false,
    }
}
pub(super) fn stage(
    tx: &Transaction,
    group: Group,
    resource: &str,
    rows: &[Value],
    mut audit: Option<&mut crate::field_audit::input::Input>,
) -> Result<()> {
    let mut insert = tx.prepare(
        "INSERT INTO discos_stage(source,resource,id,kind,attrs,relations) VALUES(?,?,?,?,?,?)",
    )?;
    let source = group.id();
    for row in rows {
        let id = text(&row["id"]).ok_or("missing id")?;
        let kind = text(&row["type"]).unwrap_or(resource);
        let a = &row["attributes"];
        if group != Group::Objects && (!a.is_object() || forbidden(row)) {
            return Err("invalid resource".into());
        }
        let links = &row["relationships"];
        let (attrs, relations) = match group {
            Group::Objects => (object(a, object_number(row)?), Value::Null),
            Group::Fragmentations => (fragmentation(a, links), Value::Null),
            _ => (a.clone(), relation_ids(links)),
        };
        if let Some(stats) = audit.as_deref_mut() {
            stats.discos(row, &attrs);
        }
        insert.execute(params![
            source,
            resource,
            id,
            kind,
            attrs.to_string(),
            relations.to_string()
        ])?;
    }
    Ok(())
}
pub(super) fn publish(tx: &Transaction, group: Group, at: &str, expected: i64) -> Result<usize> {
    let source = group.id();
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM discos_stage WHERE source=?",
        [&source],
        |r| r.get(0),
    )?;
    if expected != count || count == 0 {
        return Err("incomplete stage".into());
    }
    if matches!(group, Group::Objects | Group::Fragmentations) {
        tx.execute_batch(include_str!("../discos.sql"))?;
    }
    let (previous, written) = match group {
        Group::Objects => {
            let numbered: i64 = tx.query_row(
                "SELECT count(json_extract(attrs,'$.satno')) FROM discos_stage WHERE source=?",
                [&source],
                |r| r.get(0),
            )?;
            check_numbered(tx, numbered)?;
            crate::field_audit::input::extend_projection(
                tx,
                "discos_objects",
                crate::field_audit::input::DISCOS_EXTRA,
            )?;
            let old = tx.execute("DELETE FROM discos_objects", [])?;
            let n=tx.execute("INSERT INTO discos_objects(discos_id,norad_id,cospar_id,name,object_class,mission,mass,shape,width,height,depth,diameter,span,x_sect_max,x_sect_min,x_sect_avg,first_epoch,pred_decay_date,active,catalogued_fragments,on_orbit_catalogued_fragments,vimpel_id,updated_at)
                SELECT id,json_extract(attrs,'$.satno'),json_extract(attrs,'$.cosparId'),json_extract(attrs,'$.name'),
                json_extract(attrs,'$.objectClass'),json_extract(attrs,'$.mission'),json_extract(attrs,'$.mass'),
                json_extract(attrs,'$.shape'),json_extract(attrs,'$.width'),json_extract(attrs,'$.height'),
                json_extract(attrs,'$.depth'),json_extract(attrs,'$.diameter'),json_extract(attrs,'$.span'),
                json_extract(attrs,'$.xSectMax'),json_extract(attrs,'$.xSectMin'),json_extract(attrs,'$.xSectAvg'),
                json_extract(attrs,'$.firstEpoch'),json_extract(attrs,'$.predDecayDate'),
                json_extract(attrs,'$.active'),json_extract(attrs,'$.cataloguedFragments'),
                json_extract(attrs,'$.onOrbitCataloguedFragments'),json_extract(attrs,'$.vimpelId'),?
                FROM discos_stage WHERE source=?",params![at,source])?;
            (old, n)
        }
        Group::Fragmentations => {
            let old = tx.execute("DELETE FROM discos_fragmentation", [])?;
            let n=tx.execute("INSERT INTO discos_fragmentation(discos_id,epoch,event_type,latitude_deg,longitude_deg,altitude_km,comment,objects_url,member_count)
                SELECT id,json_extract(attrs,'$.epoch'),json_extract(attrs,'$.eventType'),json_extract(attrs,'$.latitude'),
                json_extract(attrs,'$.longitude'),json_extract(attrs,'$.altitude'),json_extract(attrs,'$.comment'),
                json_extract(attrs,'$.objectsUrl'),json_extract(attrs,'$.memberCount') FROM discos_stage WHERE source=?",[&source])?;
            (old, n)
        }
        _ => {
            let old = tx.execute("DELETE FROM discos_resource WHERE source=?", [&source])?;
            let n=tx.execute("INSERT INTO discos_resource(source,resource,discos_id,kind,attributes,relations,updated_at)
                SELECT source,resource,id,kind,attrs,relations,? FROM discos_stage WHERE source=?",params![at,source])?;
            (old, n)
        }
    };
    if written == 0 || written * 10 < previous * 9 {
        return Err("unexpected shrinkage".into());
    }
    Ok(written)
}
