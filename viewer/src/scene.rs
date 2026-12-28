//! Geocentric, ICRF-aligned axes for display only. Never feed f32 back into propagation.
use bevy::{
    math::{DMat3, DVec3},
    prelude::*,
};
use serde_json::Value;
use spaceeyes_core::{
    Core, DisplaySettings, ObjectState, SceneObject, SessionPermissions, SyncReport,
    create_headless_app,
};
use std::sync::{Arc, Mutex};
const S: &str = "leo";
const P: &str = "spacesafety.viewer";
const R: f64 = 6378.137;
fn matrix(data: &Value) -> Option<DMat3> {
    let rows: [[f64; 3]; 3] = serde_json::from_value(data.clone()).ok()?;
    let a = DMat3::from_cols_array_2d(&rows).transpose();
    (a.is_finite()
        && (a.determinant() - 1.).abs() < 1e-8
        && (a.transpose() * a).abs_diff_eq(DMat3::IDENTITY, 1e-8))
    .then_some(a)
}
#[cfg(test)]
fn positions(input: &str, frame: &str) -> Option<Vec<Vec3>> {
    load(input, frame).map(|v| v.0)
}

/// Display-only EME2000 arc. Never sent back to the risk pipeline.
pub struct Motion {
    states: Vec<spacesafety::State>,
    next: Vec<spacesafety::State>,
    fixed: DMat3,
    elapsed: u32,
}
impl Motion {
    pub fn advance(&mut self, seconds: u32, points: &mut [Vec3]) -> bool {
        if seconds > 300 || seconds < self.elapsed || points.len() != self.states.len() {
            return false;
        }
        if seconds == self.elapsed {
            return true;
        }
        self.next.clear();
        let dt = f64::from(seconds - self.elapsed);
        for state in &self.states {
            let Ok(next) = state.propagate(dt, 10.) else {
                return false;
            };
            self.next.push(next);
        }
        // R(t) = rotation about terrestrial Z relative to the initial EOP solution.
        let axes = DMat3::from_rotation_z(-7.292115e-5 * f64::from(seconds)) * self.fixed;
        for (point, s) in points.iter_mut().zip(&self.next) {
            *point = (axes * DVec3::from_array(s.r) / R).as_vec3();
        }
        std::mem::swap(&mut self.states, &mut self.next);
        self.elapsed = seconds;
        true
    }
}
pub fn load(input: &str, frame: &str) -> Option<(Vec<Vec3>, Option<Motion>)> {
    let data: Vec<Value> = serde_json::from_str(input).ok()?;
    let fleet = !frame.is_empty();
    if data.is_empty() || data.len() > if fleet { 50_000 } else { 121 } {
        return None;
    }
    let meta: Value = if fleet {
        serde_json::from_str(frame).ok()?
    } else {
        Value::Null
    };
    let mut core = Core::default();
    core.open_session_with_permissions(
        S,
        P,
        SessionPermissions {
            data_publish: true,
            time_control: true,
            ..Default::default()
        },
    )
    .ok()?;
    let shared = Arc::new(Mutex::new(core));
    let mut app = create_headless_app(shared.clone());
    app.insert_resource(DisplaySettings::new([0.; 3], 1. / R).ok()?);
    let mut output = vec![Vec3::ZERO; data.len()];
    let mut motion = None;
    let mut last = None;
    for (batch, rows) in data.chunks(if fleet { data.len() } else { 1 }).enumerate() {
        let reference = if fleet { &meta } else { &rows[0] };
        let axes = matrix(&reference["axes"])?;
        if fleet && meta["motion"].as_bool() == Some(true) {
            motion = Some(Motion {
                states: Vec::with_capacity(rows.len()),
                next: Vec::with_capacity(rows.len()),
                fixed: axes.transpose(),
                elapsed: 0,
            });
        }
        let ms = reference["ms"].as_i64()?;
        if last.is_some_and(|n| ms <= n) {
            return None;
        }
        last = Some(ms);
        let epoch = hifitime::Epoch::from_unix_seconds(ms as f64 / 1000.).to_tdb_seconds();
        {
            let mut c = shared.lock().ok()?;
            c.seek(S, P, epoch).ok()?;
            for (i, row) in rows.iter().enumerate() {
                let fixed = if fleet {
                    [row[1].as_f64()?, row[2].as_f64()?, row[3].as_f64()?]
                } else {
                    serde_json::from_value(row["metres"].clone()).ok()?
                };
                let pos = axes * DVec3::from_array(fixed) / 1000.;
                if let Some(arc) = &mut motion {
                    let v = [row[5].as_i64()?, row[6].as_i64()?, row[7].as_i64()?]
                        .map(|n| n as f64 / 100000.);
                    arc.states.push(
                        spacesafety::State {
                            r: pos.to_array(),
                            v,
                        }
                        .validate()
                        .ok()?,
                    );
                }
                if !pos.is_finite() || pos.length() < 1. {
                    return None;
                }
                c.publish_object(
                    S,
                    P,
                    &format!("point:{i}"),
                    ObjectState {
                        position_km: pos.to_array(),
                        orientation_wxyz: None,
                        epoch_tdb_seconds: epoch,
                        coverage_tdb_seconds: [epoch; 2],
                        frame: "ICRF".into(),
                        source: if fleet { "GP / EOP" } else { "ITC / EOP" }.into(),
                        // Display glyph only; the catalogue provides no physical radius here.
                        radius_km: 1.,
                    },
                )
                .ok()?;
            }
        }
        app.update();
        let world = app.world_mut();
        let status = world.resource::<SyncReport>();
        if status.core_unavailable || status.visible != rows.len() || !status.unavailable.is_empty()
        {
            return None;
        }
        for (obj, t) in world.query::<(&SceneObject, &Transform)>().iter(world) {
            let i = obj.id.strip_prefix("point:")?.parse::<usize>().ok()?;
            let v = t.translation;
            // Invert SpaceEyes display basis, then lock camera to the observed Earth.
            let p = axes.transpose() * DVec3::new(v.x as f64, -(v.z as f64), v.y as f64);
            *output.get_mut(batch + i)? = p.as_vec3();
        }
    }
    Some((output, motion))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation_order_epoch_and_units() {
        let frame = r#"{"ms":1700000000000,"axes":[[0,-1,0],[1,0,0],[0,0,1]]}"#;
        let p = positions("[[2,6378137,0,0,0],[1,0,0,7000000,0]]", frame).unwrap();
        assert!(p[0].abs_diff_eq(Vec3::X, 1e-6));
        assert!((p[1].z - 7000. / R as f32).abs() < 1e-6);
        assert!(positions("[[1,1,2,3]]", "{}").is_none());
        let row = frame.replace("}", ",\"metres\":[0,7000000,0]}");
        assert!(positions(&format!("[{row},{row}]"), "").is_none());
        let next = row.replace("1700000000000", "1700000001000");
        assert_eq!(positions(&format!("[{row},{next}]"), "").unwrap().len(), 2);
    }
}
