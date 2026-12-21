//! Nominal BRF geometry from SpaceEnv models/goes_science v0.1.59.
//! No sample interpolation, detector inversion, or mapping to a LEO spacecraft.
use crate::Result;
use serde_json::{Value, json};

pub fn geometry(field: [f64; 3]) -> Result<Value> {
    let [x, y, z] = field;
    let norm = x.hypot(y).hypot(z);
    if !norm.is_finite() || norm == 0. {
        return Err("expected nonzero finite GOES BRF vector (nT)".into());
    }
    let telescopes = |angles: [f64; 5]| {
        angles.into_iter().enumerate().map(|(i,angle)|{
            let (s,c)=angle.to_radians().sin_cos();
            let along=s*(y/norm)-c*(z/norm);
            let across=(x/norm).hypot(c*(y/norm)+s*(z/norm));
            let look=across.atan2(along).to_degrees();
            let pitch=180.-look;
            json!({"telescope":i+1,"look_axis_brf":[0.,s,-c],"arrival_velocity_axis_brf":[0.,-s,c],
                "look_field_angle_deg":look,"arrival_pitch_angle_deg":pitch,
                "nominal_arrival_pitch_bounds_deg":[(pitch-15.).max(0.),(pitch+15.).min(180.)]})
        }).collect::<Vec<_>>()
    };
    Ok(
        json!({"kind":"GOES-16 MPS-HI nominal geometry only","body_vector_nt":field,"vector_norm_nt":norm,
        "species":{"electrons":telescopes([-35.,35.,-70.,0.,70.]),"protons":telescopes([-70.,0.,70.,-35.,35.])},
        "cone_half_angle_deg":15.,"angular_response":null,"equatorial_pitch_angle":null}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn species_order_and_velocity_sign() -> Result<()> {
        let y = geometry([0., 1., 0.])?;
        for (species, expected) in [
            ("electrons", [55., 125., 20., 90., 160.]),
            ("protons", [20., 90., 160., 55., 125.]),
        ] {
            for (i, value) in expected.into_iter().enumerate() {
                let pitch = y["species"][species][i]["arrival_pitch_angle_deg"]
                    .as_f64()
                    .unwrap();
                assert!((pitch - value).abs() < 1e-10);
            }
        }
        assert!(geometry([0.; 3]).is_err());
        assert!(geometry([0., f64::NAN, 0.]).is_err());
        Ok(())
    }
    #[test]
    fn parallel_bounds_are_clipped() -> Result<()> {
        for (z, bounds) in [(1., [0., 15.]), (-1., [165., 180.])] {
            let field = geometry([0., 0., z])?;
            assert_eq!(
                field["species"]["electrons"][3]["nominal_arrival_pitch_bounds_deg"],
                json!(bounds)
            );
        }
        Ok(())
    }
}
