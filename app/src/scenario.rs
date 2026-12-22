use crate::{Result, number, read};
use serde_json::{Value, json};
use spaceenv::{
    debris::MasterCpe,
    eclipse::{ShadowModel, Sphere, visibility},
    ionosphere::ChapmanAlpha,
    irradiance::{QuadratureOptions, solar_irradiance, uniform_sphere_albedo, uniform_sphere_ir},
    magnetic::{Geodetic, MagneticModel, T96, T96Input},
    radiation::{Ae8Ap8Map, Ae8Ap8Model, DifferentialFlux, IntegralFlux},
};

fn values<const N: usize>(args: &[String]) -> Result<[f64; N]> {
    if args.len() != N {
        return Err(format!("expected {N} numbers").into());
    }
    let mut data = [0.; N];
    for (v, arg) in data.iter_mut().zip(args) {
        *v = number(arg)?
    }
    Ok(data)
}

// The supplied velocity is relative to a co-rotating atmosphere (ECEF, no winds).
pub fn drag(rho: f64, args: &[String]) -> Result<Value> {
    let [cd, area, mass, x, y, z] = values(args)?;
    if cd <= 0. || area <= 0. || mass <= 0. {
        return Err("expected positive Cd, area and mass".into());
    }
    let factor = -0.5 * rho * cd * area / mass * x.hypot(y).hypot(z);
    let accel = [x, y, z].map(|v| factor * v);
    if !accel.iter().all(|v| v.is_finite()) {
        return Err("drag overflow".into());
    }
    Ok(
        json!({"cd":cd,"area_m2":area,"mass_kg":mass,"relative_ecef_m_s":[x,y,z],"acceleration_ecef_m_s2":accel}),
    )
}

pub fn evaluate(cmd: &str, a: &[String]) -> Result<Value> {
    match (cmd, a) {
        ("chapman", _) => {
            let [peak, h, scale, sample, lo, hi] = values(a)?;
            if hi <= lo {
                return Err("invalid TEC interval".into());
            }
            let model = ChapmanAlpha::new(peak, h, scale)?;
            Ok(
                json!({"density_m3":model.density(sample)?,"vertical_electrons_m2":model.vertical_tec(lo,hi)?}),
            )
        }
        ("solar", _) => {
            let [x, y, z, sx, sy, sz, sr, r, reference_m, irradiance] = values(a)?;
            let vis = visibility(
                [x, y, z],
                Sphere {
                    center: [sx, sy, sz],
                    radius: sr,
                },
                Sphere {
                    center: [0.; 3],
                    radius: r,
                },
                ShadowModel::Disk,
            )?;
            let distance = (sx - x).hypot(sy - y).hypot(sz - z);
            Ok(
                json!({"eclipse":format!("{:?}",vis.kind),"visible_fraction":vis.visible_fraction,"direct_normal_w_m2":solar_irradiance(reference_m,irradiance,distance,vis.visible_fraction)?}),
            )
        }
        ("planet", _) => {
            let [r, d, ir, incident, reflectance, phase, tol] = values(a)?;
            let albedo = uniform_sphere_albedo(
                r,
                d,
                incident,
                reflectance,
                phase,
                QuadratureOptions {
                    absolute_tolerance_w_m2: tol,
                    max_evaluations: 100000,
                },
            )?;
            Ok(
                json!({"ir_w_m2":uniform_sphere_ir(r,d,ir)?,"albedo_w_m2":albedo.irradiance_w_m2,"estimated_error_w_m2":albedo.estimated_error_w_m2}),
            )
        }
        ("field", [cof, params @ ..]) => {
            let [year, lat, lon, h] = values(params)?;
            let f =
                MagneticModel::parse(&read(cof)?)?.evaluate(year, Geodetic::new(lat, lon, h))?;
            Ok(
                json!({"north_t":f.north_t,"east_t":f.east_t,"down_t":f.down_t,"total_t":f.total_t()}),
            )
        }
        ("field-t96", _) => {
            let [
                dynamic_pressure_npa,
                dst_nt,
                imf_by_gsm_nt,
                imf_bz_gsm_nt,
                dipole_tilt_rad,
                x,
                y,
                z,
            ] = values(a)?;
            let input = T96Input {
                dynamic_pressure_npa,
                dst_nt,
                imf_by_gsm_nt,
                imf_bz_gsm_nt,
                dipole_tilt_rad,
            };
            let position = [x, y, z];
            let field = T96::new(input)?.field_gsm_nt(position)?;
            Ok(
                json!({"model":"T96","position_gsm_re":position,"external_field_gsm_nt":field,"earth_radius_km":6371.2}),
            )
        }
        ("radiation" | "radiation-differential", [kind, path, params @ ..]) => {
            let [l, b, energy] = values(params)?;
            use Ae8Ap8Model::*;
            let model = match kind.as_str() {
                "ae8min" => Ae8Min,
                "ae8max" => Ae8Max,
                "ap8min" => Ap8Min,
                "ap8max" => Ap8Max,
                _ => return Err("unknown particle map".into()),
            };
            let map = Ae8Ap8Map::parse_ascii(model, &read(path)?)?;
            if cmd == "radiation-differential" {
                let DifferentialFlux::Available { flux_m2_s_mev } =
                    map.differential_flux(l, b, energy)?
                else {
                    return Err("unavailable or below resolution".into());
                };
                return Ok(
                    json!({"historical_model":kind,"energy_mev":energy,"differential_flux_m2_s_mev":flux_m2_s_mev,"half_step_mev":0.001}),
                );
            }
            let IntegralFlux::Available { flux_m2_s, .. } = map.integral_flux(l, b, energy)? else {
                return Err("unavailable or below resolution".into());
            };
            Ok(json!({"historical_model":kind,"energy_mev":energy,"integral_flux_m2_s":flux_m2_s}))
        }
        ("debris", [path, minimum, maximum]) => {
            let (lo, hi) = (number(minimum)?, number(maximum)?);
            if lo < 0. || hi <= lo {
                return Err("invalid diameter interval".into());
            }
            let cpe = MasterCpe::parse_limited(&read(path)?, 50001)?;
            if cpe.records.len() > 50000 {
                return Err("more than 50000 records, refusing truncated sum".into());
            }
            if cpe.records.is_empty() {
                return Err("empty CPE".into());
            }
            let mut flux = 0.;
            let mut count = 0;
            for event in &cpe.records {
                if event.object_diameter_m <= 0. || event.flux_per_m2_year < 0. {
                    return Err("invalid CPE diameter or flux".into());
                }
                if (lo..hi).contains(&event.object_diameter_m) {
                    flux += event.flux_per_m2_year;
                    count += 1;
                }
            }
            if !flux.is_finite() {
                return Err("nonfinite flux".into());
            }
            Ok(
                json!({"file_records":cpe.records.len(),"matched":count,"diameter_m_half_open":[lo,hi],"sum_of_record_flux_per_m2_year":flux}),
            )
        }
        _ => Err("unknown command or incorrect arguments, see docs/RUST-LEO-PLAN.md".into()),
    }
}
