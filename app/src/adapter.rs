use crate::Result;
use serde_json::{Value, json};
use spacesafety::{Approach, ScreeningEvent, State, Vector, covariance::transport};
pub fn run(body: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(body)?;
    if v["frame"] != "EME2000" {
        return Err("expected EME2000 coordinates".into());
    }
    let vector = |k: &str| serde_json::from_value::<Vector>(v[k].clone());
    let state = State {
        r: vector("position_km")?,
        v: vector("velocity_km_s")?,
    };
    let dt = v["elapsed_s"].as_f64().ok_or("missing elapsed_s")?;
    let c = transport(
        state,
        serde_json::from_value(v["covariance_km_s"].clone())?,
        dt,
    )?;
    let end = state.propagate(dt, 30.)?;
    Ok(
        json!({"frame":"EME2000","elapsed_s":dt,"position_km":end.r,"velocity_km_s":end.v,"covariance_km_s":c,"process_noise":false}),
    )
}

pub fn approach(a: Approach) -> Value {
    let mut v = json!({
       "tca_epoch_ms":a.tca_epoch_ms,"distance_m":a.distance_m,
       "relative_speed_km_s":a.relative_speed_km_s,"overlap_boundary":a.overlap_boundary,
       "low_relative_speed":a.low_relative_speed(),"combined_radius_m":a.combined_radius_m,
       "pc":a.pc.ok(),"interpolation":"linear EME2000",
       "model":"independent position errors, short encounter, Gaussian 2D"
    });
    if let Some(c) = a.plane_covariance_km2 {
        v["plane_covariance_km2"] = json!(c);
        v["plane_miss_m"] = json!(a.plane_miss_m)
    }
    if let Err(e) = a.pc {
        v["pc_unavailable"] = json!(e.to_string())
    }
    v
}
pub fn event(e: ScreeningEvent) -> Value {
    let mut v = approach(e.approach);
    v["primary_rtn_m"] = json!(e.primary_rtn_m);
    v["inside_primary"] = json!(e.inside_primary);
    v["inside_secondary"] = json!(e.inside_secondary);
    v
}
