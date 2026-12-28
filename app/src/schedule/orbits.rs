//! Only refresh GP / OMM snapshots. The catalogue scheduler owns SATCAT.
use super::*;

pub(super) fn run(args: &[String]) -> Result<()> {
    let mut flags = args.to_vec();
    let vault = flags
        .iter()
        .position(|s| s == "--windows-vault")
        .map(|i| flags.remove(i))
        .is_some();
    if flags
        .iter()
        .any(|s| !matches!(s.as_str(), "--once" | "--loop" | "--dry-run" | "--status"))
    {
        return Err("expected --orbits [--windows-vault] --status | --once | --loop".into());
    }
    let settings = space_track::configured_settings(vault)?;
    let mode = Mode::parse(&flags, &settings)?;
    let session = space_track::Session::new(&settings);
    execute_schedule(
        &settings,
        mode,
        Authorization {
            track: session.as_ref(),
            ..Default::default()
        },
        Lane::Orbits,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_sources_and_missing_auth() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut cycle = Cycle::read(&mut db, Authorization::default(), Lane::Orbits)?;
        assert_eq!(cycle.scope, "orbits");
        assert_eq!(cycle.rows.len(), 3);
        assert_eq!(cycle.plans.len(), 2);
        assert!(
            cycle
                .rows
                .iter()
                .any(|r| r["id"] == "space-track-gp" && r["sync_block"] == "credentials_missing")
        );
        let mut ids = Vec::new();
        cycle.execute(|e| {
            assert!(!Lane::Catalogue.accepts(e));
            ids.push(e.id().to_string());
            Ok(json!({"status":"ok"}))
        });
        ids.sort();
        assert_eq!(ids, ["public-gp", "public-spacebook-omm"]);
        Ok(())
    }

    #[test]
    fn restricted_flags() {
        for flag in ["--prompt", "--catalogue", "--pipeline", "--windows-vault"] {
            assert!(run(&["--windows-vault".into(), "--status".into(), flag.into()]).is_err());
        }
    }
}
