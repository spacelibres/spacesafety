//! Observed ITRS to GCRS transformation. No extrapolation beyond adjacent EOP rows.
use crate::{
    Result,
    covariance::{Position, positive},
    propagation::{State, Vector},
    store,
    utc::timestamp,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sofars::{
    erst::era00,
    pnp::{c2ixys, c2tcio, pom00, sp00, xys06a},
};
use std::array::from_fn;
#[cfg(feature = "http")]
pub(crate) mod display;

const DAY: f64 = 86400.;
const ARCSEC: f64 = std::f64::consts::PI / 648000.;
const UNIX_MJD: i64 = 40587;

#[derive(Clone, Copy)]
struct Eop {
    xp: f64,
    yp: f64,
    dx: f64,
    dy: f64,
    dut1: f64,
    lod: f64,
    dat: i64,
}

struct Window {
    mjd: i64,
    a: Eop,
    b: Eop,
}

impl Window {
    fn load(db: &Connection, mjd: i64) -> Result<Self> {
        let mut q = db.prepare(
            "SELECT x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s
          FROM earth_orientation WHERE mjd=?1 AND date(?1+2400000.5) <=
          (SELECT last_observed FROM environment_snapshot WHERE source='CelesTrak EOP CSV')",
        )?;
        let mut read = |day: i64| -> Result<Eop> {
            let mut rows = q.query([day])?;
            let r = rows
                .next()?
                .ok_or_else(|| format!("missing observed EOP for MJD {day}"))?;
            let value = |i, limit: f64| -> Result<f64> {
                let v = r.get::<_, f64>(i)?;
                if !v.is_finite() || v.abs() > limit {
                    return Err("invalid EOP".into());
                }
                Ok(v)
            };
            Ok(Eop {
                xp: value(0, 2.)? * ARCSEC,
                yp: value(1, 2.)? * ARCSEC,
                dx: value(2, 1.)? * ARCSEC,
                dy: value(3, 1.)? * ARCSEC,
                dut1: value(4, 1.)?,
                lod: value(5, 0.1)?,
                dat: r.get(6)?,
            })
        };
        let (a, b) = (read(mjd)?, read(mjd + 1)?);
        Self::checked(mjd, a, b)
    }
    fn checked(mjd: i64, a: Eop, b: Eop) -> Result<Self> {
        if !(10..=100).contains(&a.dat)
            || !(10..=100).contains(&b.dat)
            || a.dat.abs_diff(b.dat) > 1
            || (b.dut1 - a.dut1 - (b.dat - a.dat) as f64).abs() > 0.1
        {
            return Err("invalid leap or discontinuous EOP".into());
        }
        Ok(Self { mjd, a, b })
    }
    fn duration(&self) -> f64 {
        DAY + (self.b.dat - self.a.dat) as f64
    }
    fn interpolate(&self, seconds: f64) -> Eop {
        let (a, b) = (self.a, self.b);
        let f = seconds / self.duration();
        let mix = |x: f64, y: f64| x + f * (y - x);
        // Hermite interpolation of UT1-TAI, expressed relative to today's DAT.
        let delta = b.dut1 - a.dut1 - (b.dat - a.dat) as f64;
        let dut1 = a.dut1 + f * f * (3. - 2. * f) * delta
            - f * (1. - f) * ((1. - f) * a.lod - f * b.lod) * self.duration() / DAY;
        Eop {
            xp: mix(a.xp, b.xp),
            yp: mix(a.yp, b.yp),
            dx: mix(a.dx, b.dx),
            dy: mix(a.dy, b.dy),
            dut1,
            dat: a.dat,
            lod: mix(a.lod, b.lod),
        }
    }
    fn rotation(&self, sec: f64) -> Position {
        let e = self.interpolate(sec);
        rotation(
            self.mjd as f64 + 2400000.5,
            (sec + e.dat as f64 + 32.184) / DAY,
            (sec + e.dut1) / DAY,
            e,
        )
    }
}

fn transpose(m: Position) -> Position {
    from_fn(|i| from_fn(|j| m[j][i]))
}
fn apply(m: Position, v: Vector) -> Vector {
    from_fn(|i| (0..3).map(|j| m[i][j] * v[j]).sum())
}

fn rotation(jd: f64, tt: f64, ut1: f64, e: Eop) -> Position {
    let (x, y, s) = xys06a(jd, tt);
    let celestial = c2ixys(x + e.dx, y + e.dy, s);
    let polar = pom00(e.xp, e.yp, sp00(jd, tt));
    transpose(c2tcio(&celestial, era00(jd, ut1), &polar))
}

pub(crate) struct Transform {
    rotation: Position,
    rate: Position,
}
impl Transform {
    fn at(w: &Window, t: f64) -> Self {
        let r = w.rotation(t);
        // Differentiate R itself so the transport term includes precession and polar motion.
        // One-sided second-order differences at the edges stay inside the observation window.
        let h = 0.5;
        let rate = if t >= h && t + h <= w.duration() {
            let (a, b) = (w.rotation(t - h), w.rotation(t + h));
            from_fn(|i| from_fn(|j| (b[i][j] - a[i][j]) / (2. * h)))
        } else {
            let step = if t < h { h } else { -h };
            let (a, b) = (w.rotation(t + step), w.rotation(t + 2. * step));
            from_fn(|i| from_fn(|j| (-3. * r[i][j] + 4. * a[i][j] - b[i][j]) / (2. * step)))
        };
        Self { rotation: r, rate }
    }
    pub(crate) fn state(&self, s: State) -> Result<State> {
        let v = apply(self.rotation, s.v);
        let transport = apply(self.rate, s.r);
        Ok(State {
            r: apply(self.rotation, s.r),
            v: from_fn(|i| v[i] + transport[i]),
        }
        .validate()?)
    }
    pub(crate) fn terrestrial(&self, s: State) -> Result<State> {
        let inverse = transpose(self.rotation);
        let r = apply(inverse, s.r);
        let transport = apply(self.rate, r);
        let v = apply(inverse, from_fn(|i| s.v[i] - transport[i]));
        Ok(State { r, v }.validate()?)
    }
    #[cfg(feature = "http")]
    pub(crate) fn axes(&self, to_fixed: bool) -> Position {
        if to_fixed {
            transpose(self.rotation)
        } else {
            self.rotation
        }
    }
    pub(crate) fn position_covariance(&self, c: Position) -> Option<Position> {
        if !positive(&c) {
            return None;
        }
        let r = self.rotation;
        let rc: Position = from_fn(|i| apply(c, r[i]));
        let out: Position = from_fn(|i| apply(r, rc[i]));
        positive(&out).then_some(out)
    }
}

#[derive(Default)]
pub(crate) struct Orientation(Option<Window>);
impl Orientation {
    pub(crate) fn at(&mut self, db: &Connection, ms: i64) -> Result<Transform> {
        self.at_precise(db, ms, 0)
    }
    pub(crate) fn at_precise(
        &mut self,
        db: &Connection,
        ms: i64,
        sub_ms_ns: u32,
    ) -> Result<Transform> {
        if sub_ms_ns >= 1_000_000 {
            return Err("invalid submillisecond time".into());
        }
        let mjd = ms.div_euclid(86400000) + UNIX_MJD;
        if self.0.as_ref().is_none_or(|w| w.mjd != mjd) {
            self.0 = Some(Window::load(db, mjd)?)
        }
        let w = self.0.as_ref().unwrap();
        let sec = ms.rem_euclid(86400000) as f64 / 1000. + f64::from(sub_ms_ns) * 1e-9;
        if sec >= w.duration() {
            return Err("invalid UTC second".into());
        }
        Ok(Transform::at(w, sec))
    }
}
pub fn convert(epoch: &str, state: State) -> Result<Value> {
    let (label, ms) = timestamp(epoch)?;
    if label
        .strip_suffix('Z')
        .and_then(|v| v.split_once('.'))
        .is_some_and(|(_, frac)| frac.bytes().skip(3).any(|v| v != b'0'))
    {
        return Err("epoch must be representable in UTC milliseconds".into());
    }
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let mut orientation = Orientation::default();
    let transform = orientation.at(&tx, ms)?;
    let s = transform.state(state.validate()?)?;
    let w = orientation.0.as_ref().unwrap();
    let sha: String = tx.query_row(
        "SELECT sha256 FROM environment_snapshot WHERE source='CelesTrak EOP CSV'",
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"epoch_utc":label,"epoch_ms":ms,"input":"ITRS","output":"GCRS","model":"IAU 2006/2000A",
        "observed_mjd":[w.mjd,w.mjd+1],"eop_snapshot_sha256":sha,"position_km":s.r,"velocity_km_s":s.v}),
    )
}

#[cfg(test)]
mod tests;
