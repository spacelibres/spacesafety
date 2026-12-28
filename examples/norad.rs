use spacesafety::{
    State,
    norad::{Candidate, resolve},
};
fn main() -> spacesafety::Result<()> {
    let state = State {
        r: [6878.137, 0., 0.],
        v: [0., 0., 7.5],
    };
    let candidate = Candidate {
        name: "EXAMPLE",
        norad_id: 42,
        decayed: false,
        inclination_deg: Some(90.),
        apogee_km: Some(510.),
        perigee_km: Some(490.),
    };
    let check = resolve("EXAMPLE", [state], [candidate])?;
    assert_eq!(check.norad_id, Some(42));
    Ok(())
}
