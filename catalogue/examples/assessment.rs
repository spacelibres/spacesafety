//! Inspect the local safety picture without a server or network access.
use rusqlite::{Connection, OpenFlags};
fn main() -> spacesafety_catalogue::Result<()> {
    let mut db = Connection::open_with_flags(
        std::env::var("SPACE_SAFETY_DB")?,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let tx = db.transaction()?;
    let report = spacesafety_catalogue::assessment::read(&tx, ms.try_into()?)?;
    let cdm = &report.alert_clocks.cdm;
    eprintln!(
        "CDM sync {:?}, checked {:?}, latest issued {:?}",
        cdm.state, cdm.confirmed, cdm.latest_issued
    );
    if let Some(s) = &report.local_sweep {
        for g in s.by_kind.iter().flatten() {
            eprintln!("{:?} × {:?} {}", g.kinds[0], g.kinds[1], g.events);
        }
        if let Some(c) = &s.comparison {
            eprintln!(
                "{} replaced, {} baseline only, {} updated only, {} shared ({} identical inputs)",
                c.replaced, c.baseline_only, c.updated_only, c.both, c.unchanged
            );
        }
        if let Some(v) = &s.verification {
            eprintln!(
                "{} of {} local approaches have a fit outside 1 km",
                v.outside, s.events
            );
        }
        for event in s.map_events.iter().take(1) {
            eprintln!(
                "Nearest pair {:?} at {} UTC, GP sources {:?}",
                event.approach.ids,
                event.approach.tca.naive_utc(),
                event.approach.sources
            );
        }
        eprintln!(
            "{} / {} LEO screened, {} approaches remaining until {}",
            s.coverage.screened, s.coverage.total, s.events, s.until
        );
    }
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
