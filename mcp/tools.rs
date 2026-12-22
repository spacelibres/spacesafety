use serde::Deserialize;
use serde_json::{Value, json};
use spacesafety::{Approach, Matrix, Sample, State, Vector};
pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Propagation {
    position_km: Vector,
    velocity_km_s: Vector,
    elapsed_s: f64,
    covariance_km_s: Option<Matrix<6>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    epoch_ms: i64,
    position_km: Vector,
    velocity_km_s: Vector,
    position_covariance_km2: Option<Matrix<3>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    primary: Vec<Point>,
    secondary: Vec<Point>,
    combined_radius_m: Option<f64>,
}

fn track(points: Vec<Point>) -> Result<Vec<Sample>> {
    if !(2..=2048).contains(&points.len()) {
        return Err("expected 2–2048 points".into());
    }
    Ok(points
        .into_iter()
        .map(|p| Sample {
            epoch_ms: p.epoch_ms,
            state: State {
                r: p.position_km,
                v: p.velocity_km_s,
            },
            position_covariance_km2: p.position_covariance_km2,
        })
        .collect())
}

fn geometry(a: Approach) -> Value {
    json!({
    "tca_epoch_ms":a.tca_epoch_ms,"distance_m":a.distance_m,
    "relative_speed_km_s":a.relative_speed_km_s,"overlap_boundary":a.overlap_boundary,
    "low_relative_speed":a.low_relative_speed(),"combined_radius_m":a.combined_radius_m,
    "pc":a.pc.ok(),"pc_unavailable":a.pc.err().map(|e|e.to_string()),
    "plane_covariance_km2":a.plane_covariance_km2,"plane_miss_m":a.plane_miss_m
    })
}

pub fn call(name: &str, args: Value) -> Result<Value> {
    if name == "classify_pc" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Report {
            pc: Option<f64>,
            high: Option<f64>,
            medium: Option<f64>,
        }
        use spacesafety::risk::Thresholds;
        let r: Report = serde_json::from_value(args)?;
        let defaults = Thresholds::default();
        let t = Thresholds::new(
            r.high.unwrap_or(defaults.high()),
            r.medium.unwrap_or(defaults.medium()),
        )?;
        return Ok(json!({"band":t.classify(r.pc).key(),"high":t.high(),"medium":t.medium()}));
    }
    if name == "propagate_gp" {
        return crate::gp::call(args);
    }
    if name == "propagate" {
        let p: Propagation = serde_json::from_value(args)?;
        let s = State {
            r: p.position_km,
            v: p.velocity_km_s,
        };
        let end = s.propagate(p.elapsed_s, 30.)?;
        let c = p
            .covariance_km_s
            .map(|c| spacesafety::transport(s, c, p.elapsed_s))
            .transpose()?;
        return Ok(
            json!({"model":"two-body + J2, RK4 30 s, no drag or process noise","frame":"EME2000","position_km":end.r,"velocity_km_s":end.v,"elapsed_s":p.elapsed_s,"covariance_km_s":c}),
        );
    }
    let p: Pair = serde_json::from_value(args)?;
    let a = track(p.primary)?;
    let b = track(p.secondary)?;
    let mut response = json!({"frame":"EME2000","model":"linear interpolation, independent errors, short-encounter Gaussian Pc"});
    match name {
        "closest" => {
            response["approach"] = geometry(spacesafety::closest(&a, &b, p.combined_radius_m)?)
        }
        "screen" => {
            let s = spacesafety::screen(&a, &b, p.combined_radius_m)?
                .ok_or("no positive-duration overlap")?;
            response["minimum_m"] = json!(s.minimum_m);
            response["closest_ms"] = json!(s.closest_ms);
            response["events"] = Value::Array(
                s.events
                    .into_iter()
                    .map(|e| {
                        let mut v = geometry(e.approach);
                        v["primary_rtn_m"] = json!(e.primary_rtn_m);
                        v["inside_primary"] = json!(e.inside_primary);
                        v["inside_secondary"] = json!(e.inside_secondary);
                        v
                    })
                    .collect(),
            );
        }
        _ => return Err("unknown tool".into()),
    }
    Ok(response)
}

pub fn list() -> Value {
    let array =
        |n: usize, item: Value| json!({"type":"array","minItems":n,"maxItems":n,"items":item});
    let vector = |n| array(n, json!({"type":"number"}));
    let matrix = |n| array(n, vector(n));
    let track = json!({"type":"array","minItems":2,"maxItems":2048,"items":{
    "type":"object","additionalProperties":false,"required":["epoch_ms","position_km","velocity_km_s"],
    "properties":{"epoch_ms":{"type":"integer","description":"UTC Unix milliseconds, strictly increasing"},"position_km":vector(3),"velocity_km_s":vector(3),"position_covariance_km2":matrix(3)}
    }});
    let pair = json!({"type":"object","additionalProperties":false,"required":["primary","secondary"],
 "properties":{"primary":track,"secondary":track,"combined_radius_m":{"type":"number","exclusiveMinimum":0}}});
    let state = json!({"type":"object","additionalProperties":false,"required":["position_km","velocity_km_s","elapsed_s"],
 "properties":{"position_km":vector(3),"velocity_km_s":vector(3),"elapsed_s":{"type":"number","minimum":-3000000,"maximum":3000000},"covariance_km_s":matrix(6)}});
    let tool = |name: &str, description: &str, schema: &Value| {
        json!({"name":name,"description":description,"inputSchema":schema,
 "annotations":{"readOnlyHint":true,"openWorldHint":false,"destructiveHint":false,"idempotentHint":true}})
    };
    json!({"tools":[
    tool("classify_pc","Label a reported fractional Pc. Missing or out-of-range Pc is unknown. Inclusive thresholds, 0 < medium < high <= 1. No maneuver guidance.",&json!({"type":"object","additionalProperties":false,"properties":{"pc":{"type":["number","null"]},"high":{"type":"number","default":0.0001},"medium":{"type":"number","default":0.00001}}})),
    tool("propagate","Propagate EME2000 km and km/s using J2 RK4. Optional 6x6 covariance ordered x,y,z,vx,vy,vz.",&state),
    tool("propagate_gp","Sample a TLE or GP within seven days of epoch with SGP4. Only EME2000 states may be passed to closest or screen. No covariance.",&crate::gp::schema()),
    tool("closest","Closest point over overlapping EME2000 tracks. Pc requires both position covariances and combined radius.",&pair),
    tool("screen","Grouped local minima within bidirectional RTN boxes (2,44,51 km) for two EME2000 tracks.",&pair)
    ]})
}
