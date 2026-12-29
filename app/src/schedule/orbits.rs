//! Separate restricted schedulers for orbital elements and time-sensitive alerts.
use super::*;

pub(super) fn run_scoped(args: &[String], lane: Lane) -> Result<()> {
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
        return Err("expected --reference, --orbits or --alerts followed by [--windows-vault] --status | --once | --loop".into());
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
        lane,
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
    fn monitor_has_only_six_public_feeds() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut cycle = Cycle::read(&mut db, Authorization::default(), Lane::Monitor)?;
        assert_eq!(cycle.scope, "monitor");
        let mut ids = Vec::new();
        cycle.execute(|e| {
            for other in [Lane::Catalogue, Lane::Orbits, Lane::Alerts, Lane::Reference] {
                assert!(!other.accepts(e));
            }
            ids.push(e.id());
            Ok(json!({"status":"ok"}))
        });
        ids.sort();
        assert_eq!(
            ids,
            [
                "celestrak-eop-csv",
                "celestrak-sw-csv",
                "public-manifest",
                "public-radio",
                "public-socrates",
                "public-solar"
            ]
        );
        Ok(())
    }
    #[test]
    fn references_are_isolated() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut cycle = Cycle::read(&mut db, Authorization::default(), Lane::Reference)?;
        assert_eq!(cycle.scope, "reference");
        assert_eq!(cycle.rows.len(), 9);
        assert_eq!(
            cycle
                .rows
                .iter()
                .filter(|r| r["sync_block"] == "credentials_missing")
                .count(),
            3
        );
        let mut ids = Vec::new();
        cycle.execute(|e| {
            assert!(
                !Lane::Alerts.accepts(e) && !Lane::Orbits.accepts(e) && !Lane::Catalogue.accepts(e)
            );
            ids.push(e.id().to_string());
            Ok(json!({"status":"ok"}))
        });
        ids.sort();
        assert_eq!(
            ids,
            [
                "spacebook-entity-tle",
                "spacebook-eop",
                "spacebook-omm-kvn",
                "spacebook-omm-xml",
                "spacebook-spaceweather",
                "spacebook-xp-tle"
            ]
        );
        Ok(())
    }

    #[test]
    fn alerts_are_isolated() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut cycle = Cycle::read(&mut db, Authorization::default(), Lane::Alerts)?;
        assert_eq!(cycle.scope, "alerts");
        assert_eq!(cycle.rows.len(), 2);
        assert_eq!(cycle.rows[0]["id"], "space-track-cdm-public");
        assert_eq!(cycle.rows[0]["interval_minutes"], 60);
        assert_eq!(cycle.rows[1]["id"], "space-track-tip");
        assert_eq!(cycle.rows[1]["interval_minutes"], 360);
        assert!(
            cycle
                .rows
                .iter()
                .all(|row| row["sync_block"] == "credentials_missing")
        );
        cycle.execute(|_| panic!("unauthorized refresh"));
        assert!(run_scoped(&["--orbits".into(), "--loop".into()], Lane::Alerts).is_err());
        assert!(!Lane::Alerts.accepts(Endpoint::Public(Source::Socrates)));
        Ok(())
    }
    #[test]
    fn alert_schedule_respects_disable_and_claims() -> Result<()> {
        let db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        db.execute_batch("INSERT INTO data_sources(id,label,kind,format,refresh_minutes,enabled,created_at,updated_at,last_success_at) VALUES
        ('space-track-cdm-public','','','',1,1,'','','1970-01-01T00:00:00Z'),('space-track-tip','','','',360,0,'','',NULL);")?;
        let cdm = Endpoint::Track(space_track::Feed::Cdm);
        assert_eq!(cdm.plan(&db, 3_599_999)?.status, "not_due");
        assert_eq!(cdm.plan(&db, 3_600_000)?.status, "due");
        assert_eq!(
            Endpoint::Track(space_track::Feed::Tip)
                .plan(&db, 4_000_000)?
                .status,
            "disabled"
        );
        db.execute_batch("INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES('1','space-track-cdm-public','1970-01-01T01:00:00Z','running',1);")?;
        assert_eq!(cdm.plan(&db, 3_600_001)?.status, "running");
        Ok(())
    }
    #[test]
    fn restricted_flags() {
        for flag in ["--prompt", "--catalogue", "--pipeline", "--windows-vault"] {
            assert!(
                run_scoped(
                    &["--windows-vault".into(), "--status".into(), flag.into()],
                    Lane::Orbits
                )
                .is_err()
            );
        }
    }
}
