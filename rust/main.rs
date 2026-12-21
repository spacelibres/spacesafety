#![forbid(unsafe_code)]
mod scenario;
mod store;
mod upstream;
mod weather;
use serde_json::{Value, json};
use std::io::Read;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn read(path: &str) -> Result<String> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut data = String::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err("input exceeds 4 MiB".into());
    }
    Ok(data)
}
fn number(value: &str) -> Result<f64> {
    let x = value.parse::<f64>()?;
    if !x.is_finite() {
        return Err("expected finite number".into());
    }
    Ok(x)
}
fn run(args: &[String]) -> Result<Value> {
    let Some((cmd, a)) = args.split_first() else {
        return Err("expected command, see docs/RUST-LEO-PLAN.md".into());
    };
    let output = match (cmd.as_str(), a) {
        ("import-environment", [sw, eop]) => store::import(&read(sw)?, &read(eop)?)?,
        ("spaceenv-check", []) => upstream::check()?,
        ("weather", [sw, eop]) => weather::overview(&read(sw)?, &read(eop)?)?,
        ("atmosphere", [sw, date, seconds, height, lat, lon, lst, extra @ ..]) => {
            let geo = weather::Point {
                utc_seconds: number(seconds)?,
                altitude_m: number(height)?,
                latitude_rad: number(lat)?,
                longitude_rad: number(lon)?,
                solar_hours: number(lst)?,
            };
            weather::atmosphere(&read(sw)?, date, geo, extra)?
        }
        _ => scenario::evaluate(cmd, a)?,
    };
    Ok(
        json!({"spacesafety":env!("CARGO_PKG_VERSION"),"spaceenv":env!("SPACEENV_VERSION"),"spaceenv_commit":env!("SPACEENV_COMMIT"),"command":cmd,"result":output}),
    )
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    println!("{}", serde_json::to_string_pretty(&run(&args)?)?);
    Ok(())
}

#[cfg(test)]
mod tests;
