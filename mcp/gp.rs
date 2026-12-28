//! Pure, bounded SGP4 sampling. A failed point invalidates the whole track.
use serde::Deserialize;
use serde_json::{Value, json};
use spacesafety_gp::{
    Elements, Frame, MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
};

const MAX_POINTS: usize = 1024;
const WEEK: i64 = 604_800_000;

pub fn inspect(args: Value) -> super::tools::Result<Value> {
    let t: Tle = serde_json::from_value(args).map_err(|_| "expected line1 and line2")?;
    let r =
        spacesafety_gp::tle::inspect(&t.line1, &t.line2).map_err(|_| "invalid type 0 or 4 TLE")?;
    Ok(
        json!({"record":r,"model":if r.ephemeris_type==4 {"unsupported_xp"} else {"sgp4"},"propagated":false}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tle {
    line1: String,
    line2: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Source {
    Tle(Tle),
    Gp(MeanElements),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    elements: Source,
    start_epoch_ms: Option<i64>,
    offset_ms: Option<i64>,
    count: Option<usize>,
    step_ms: Option<i64>,
    frame: Option<String>,
}

pub fn schema() -> Value {
    let angle = json!({"type":"number","minimum":0,"maximum":360});
    let fields = json!({
        "norad_id":{"type":"integer","minimum":1,"maximum":999999999},
        "epoch":{"type":"string","format":"date-time","description":"UTC GP epoch with original fractional seconds"},
        "ephemeris_type":{"type":"integer","enum":[0,2,3]},
        "inclination_deg":{"type":"number","minimum":0,"maximum":180},
        "raan_deg":angle,"eccentricity":{"type":"number","minimum":0,"exclusiveMaximum":1},
        "arg_perigee_deg":angle,"mean_anomaly_deg":angle,
        "mean_motion_rev_per_day":{"type":"number","exclusiveMinimum":0},
        "bstar":{"type":"number"}
    });
    let required = fields.as_object().unwrap().keys().collect::<Vec<_>>();
    let line = json!({"type":"string","minLength":69,"maxLength":69});
    json!({"type":"object","additionalProperties":false,"required":["elements"],"properties":{
        "elements":{"description":"Use the tle or gp object from SpaceSafety /api/v1/tle.","anyOf":[
        {"type":"object","additionalProperties":false,"properties":{"line1":line,"line2":line},"required":["line1","line2"]},
        {"type":"object","additionalProperties":false,"properties":fields,"required":required}]},
        "start_epoch_ms":{"type":"integer","description":"Absolute UTC Unix ms. Omit offset_ms when using this."},
        "offset_ms":{"type":"integer","minimum":-WEEK,"maximum":WEEK,"description":"From element epoch, default 0. Omit start_epoch_ms when using this."},
        "count":{"type":"integer","minimum":1,"maximum":MAX_POINTS,"default":1},
        "step_ms":{"type":"integer","minimum":1,"maximum":WEEK,"default":60000},
        "frame":{"type":"string","enum":["EME2000","TEME"],"default":"EME2000"}
    }})
}

pub fn call(args: Value) -> super::tools::Result<Value> {
    let q: Request = serde_json::from_value(args)
        .map_err(|_| "expected TLE lines or GP fields and valid sampling parameters")?;
    let count = q.count.unwrap_or(1);
    let step = q.step_ms.unwrap_or(60000);
    if !(1..=MAX_POINTS).contains(&count) || !(1..=WEEK).contains(&step) {
        return Err("invalid count or step_ms".into());
    }
    let frame = match q.frame.as_deref().unwrap_or("EME2000") {
        "EME2000" => Frame::Eme2000,
        "TEME" => Frame::Teme,
        _ => return Err("expected EME2000 or TEME".into()),
    };
    let (gp, source) = decode(q.elements)?;
    let start = match (q.start_epoch_ms, q.offset_ms) {
        (Some(ms), None) => DateTime::<Utc>::from_timestamp_millis(ms),
        (None, offset) if offset.unwrap_or_default().unsigned_abs() <= WEEK as u64 => gp
            .epoch
            .checked_add_signed(Duration::milliseconds(offset.unwrap_or_default())),
        _ => return Err("use one start time within seven days of epoch".into()),
    }
    .ok_or("invalid start time")?;
    let end = start
        .checked_add_signed(Duration::milliseconds((count - 1) as i64 * step))
        .ok_or("invalid end time")?;
    let limit = Duration::days(7);
    if start - gp.epoch < -limit || end - gp.epoch > limit {
        return Err("all samples must be within seven days of element epoch".into());
    }
    let orbit = Orbit::from_gp(&gp).map_err(|_| "unsupported GP elements")?;
    let mut states = Vec::with_capacity(count);
    for i in 0..count {
        let at = start + Duration::milliseconds(i as i64 * step);
        let s = orbit
            .at_utc(at, frame)
            .map_err(|err| format!("SGP4 sample {i} failed: {err:?}"))?;
        states.push(json!({"epoch_ms":at.timestamp_millis(),"position_km":s.position_km,"velocity_km_s":s.velocity_km_s}));
    }
    Ok(
        json!({"model":"SGP4","input":source,"norad_id":gp.norad_id,"element_epoch":gp.epoch,
        "frame":q.frame.as_deref().unwrap_or("EME2000"),"has_covariance":false,
        "start_utc":start,"end_utc":end,"step_ms":step,"states":states}),
    )
}

fn decode(input: Source) -> super::tools::Result<(MeanElements, &'static str)> {
    let (gp, source) = match input {
        Source::Gp(e) => (e, "GP"),
        Source::Tle(t) => {
            if [&t.line1, &t.line2]
                .iter()
                .any(|line| line.len() != 69 || !line.is_ascii())
            {
                return Err("expected two 69-byte TLE lines".into());
            }
            let elements = Elements::from_tle(None, t.line1.as_bytes(), t.line2.as_bytes())
                .map_err(|_| "invalid TLE pair or checksum")?;
            (MeanElements::from(&elements), "TLE")
        }
    };
    if !(1..=999999999).contains(&gp.norad_id) {
        return Err("invalid NORAD ID".into());
    }

    Ok((gp, source))
}

pub fn arc_schema() -> Value {
    let elements = &schema()["properties"]["elements"];
    json!({"type":"object","additionalProperties":false,"required":["elements","operator_norad_id","frame","points"],"properties":{
        "elements":elements,
        "operator_norad_id":{"type":"integer","minimum":1,"maximum":999999999},
        "frame":{"type":"string","enum":["EME2000"]},
        "points":{"type":"array","minItems":1,"maxItems":MAX_POINTS,"items":{"type":"object","additionalProperties":false,
            "required":["epoch_ms","position_km"],"properties":{"epoch_ms":{"type":"integer"},
            "position_km":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}}}}}
    }})
}

pub fn arc(args: Value) -> super::tools::Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        elements: Source,
        operator_norad_id: u64,
        frame: String,
        points: Vec<spacesafety_gp::arc::Position>,
    }
    let q: Query =
        serde_json::from_value(args).map_err(|_| "expected GP or TLE and operator positions")?;
    if q.frame != "EME2000" || !(1..=MAX_POINTS).contains(&q.points.len()) {
        return Err("expected 1 to 1024 EME2000 points".into());
    }
    let (g, _) = decode(q.elements)?;
    let profile = g
        .compare_arc(q.operator_norad_id, q.points)
        .map_err(|_| "invalid elements, mismatched object, position or sample order")?;
    Ok(json!({"frame":"EME2000","norad_id":g.norad_id,"element_epoch":g.epoch,"profile":profile}))
}

pub fn sources_schema() -> Value {
    let elements = &schema()["properties"]["elements"];
    json!({"type":"object","additionalProperties":false,"required":["sources"],"properties":{
        "sources":{"type":"array","minItems":2,"maxItems":16,"items":{"type":"object","additionalProperties":false,
            "required":["id","elements"],"properties":{"id":{"type":"string","pattern":"^[A-Za-z0-9._-]{1,64}$"},"elements":elements}}},
        "uncontrolled":{"type":"boolean"},"semi_major_axis_km":{"type":"number","exclusiveMinimum":0}
    }})
}

pub fn sources(args: Value) -> super::tools::Result<Value> {
    use spacesafety_gp::agreement::{Context, Input, compare};
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Named {
        id: String,
        elements: Source,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        sources: Vec<Named>,
        #[serde(default)]
        uncontrolled: bool,
        semi_major_axis_km: Option<f64>,
    }
    let q: Query = serde_json::from_value(args).map_err(|_| "expected named GP or TLE sources")?;
    if !(2..=16).contains(&q.sources.len()) {
        return Err("expected 2 to 16 sources".into());
    }
    let mut sources = Vec::new();
    for item in q.sources {
        if !(1..=64).contains(&item.id.len())
            || !item
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("invalid source id".into());
        }
        let (g, _) = decode(item.elements)?;
        Orbit::from_gp(&g).map_err(|_| "invalid GP elements")?;
        sources.push((item.id, g));
    }
    let values = sources
        .iter()
        .map(|(k, g)| (k.as_str(), Input::Elements(*g)))
        .collect::<Vec<_>>();
    let report = compare(
        sources[0].1.norad_id,
        &values,
        Context {
            uncontrolled: q.uncontrolled,
            semi_major_axis_km: q.semi_major_axis_km,
        },
    )
    .map_err(|_| "expected distinct sources for one object and valid context")?;
    Ok(json!({"frame":"EME2000","comparison":report}))
}

pub fn comparison_schema() -> Value {
    let input = &schema()["properties"]["elements"];
    json!({"type":"object","additionalProperties":false,"required":["first","second"],"properties":{"first":input,"second":input}})
}

pub fn compare(args: Value) -> super::tools::Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pair {
        first: Source,
        second: Source,
    }
    let pair: Pair =
        serde_json::from_value(args).map_err(|_| "expected first and second TLE or GP")?;
    let (a, first) = decode(pair.first)?;
    let (b, second) = decode(pair.second)?;
    if a.norad_id != b.norad_id {
        return Err("expected matching NORAD ids".into());
    }
    let result = a.compare_joint(&b).map_err(|e| match e {
        spacesafety_gp::Error::Time => {
            "comparison outside time domain (maximum epoch gap seven days)"
        }
        spacesafety_gp::Error::Decayed => "decayed at joint epoch",
        spacesafety_gp::Error::Elements => "invalid GP elements",
        spacesafety_gp::Error::Propagation => "SGP4 propagation failed",
    })?;
    let fields = if a.epoch == b.epoch {
        Some(
            a.differing_parameters(&b)
                .map_err(|_| "invalid element pair")?,
        )
    } else {
        None
    };
    Ok(
        json!({"model":"SGP4","frame":"EME2000","first_input":first,"second_input":second,"comparison":result,"same_epoch_differences":fields}),
    )
}
