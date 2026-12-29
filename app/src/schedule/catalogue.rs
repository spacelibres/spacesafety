//! Opt-in catalogue refresh. No orbit, screening, environment or wide-table work.
use super::*;
use download::sweep;
mod access;
#[cfg(windows)]
mod vault;

#[cfg(windows)]
pub(crate) fn load_track(settings: &mut Settings) -> Result<()> {
    vault::load_track(settings)
}

pub(crate) fn load_discos(settings: &mut Settings) -> Result<()> {
    #[cfg(windows)]
    {
        vault::load_discos(settings)
    }
    #[cfg(not(windows))]
    {
        let _ = settings;
        Err("--windows-vault requires Windows".into())
    }
}

pub(crate) fn load_keeptrack(settings: &mut Settings) -> Result<()> {
    #[cfg(windows)]
    {
        vault::load_keeptrack(settings)
    }
    #[cfg(not(windows))]
    {
        let _ = settings;
        Err("--windows-vault requires Windows".into())
    }
}

pub(super) fn selected(endpoint: Endpoint) -> bool {
    matches!(
        endpoint,
        Endpoint::Public(Source::Satcat | Source::BookCat)
            | Endpoint::Track(space_track::Feed::Satcat)
            | Endpoint::Discos(discos::Group::Objects)
            | Endpoint::KeepTrack(Group::Catalogue)
    )
}
pub(super) fn configured(endpoint: Endpoint, auth: Authorization) -> bool {
    match endpoint {
        Endpoint::Track(_) => auth.track.is_some(),
        Endpoint::KeepTrack(_) => auth.keeptrack.is_some(),
        Endpoint::Discos(_) => auth.discos.is_some(),
        _ => true,
    }
}

fn summarize(cycle: &Cycle, live: bool, archives: Value, book: Value) -> Value {
    let mut out = cycle.report(live);
    let failed = cycle.failed
        || archives["failed"] == true
        || archives["invalid"]
            .as_array()
            .is_some_and(|s| !s.is_empty())
        || book["failed"] == true;
    let pending = cycle
        .rows
        .iter()
        .any(|r| r["result"]["status"] == "partial");
    let partial = failed
        || pending
        || archives["partial"] == true
        || cycle.rows.iter().any(|r| {
            !r["sync_block"].is_null()
                || matches!(
                    r["state"].as_str(),
                    Some("running" | "retry_later" | "disabled")
                )
                || matches!(r["result"]["status"].as_str(), Some("running" | "disabled"))
        })
        || archives["skipped"]
            .as_object()
            .is_some_and(|m| m.values().any(|s| s == "disabled"))
        || archives["rows"].as_array().is_some_and(|rows| {
            rows.iter().any(|r| {
                matches!(
                    r["state"].as_str(),
                    Some("running" | "retry_later" | "disabled")
                )
            })
        });
    out["archives"] = archives;
    out["book"] = book;
    out["failed"] = json!(failed);
    out["partial"] = json!(partial);
    out["page_pending"] = json!(pending);
    out
}

fn round(settings: &Settings, live: bool) -> Result<Value> {
    let path = settings.database();
    let _lease = live
        .then(|| sweep::acquire(&path, Path::new("data/archive")))
        .transpose()?;
    let token = settings
        .get(keeptrack::KEY)
        .filter(|s| !s.trim().is_empty());
    let esa = settings.get(discos::KEY).filter(|s| !s.trim().is_empty());
    let session = space_track::Session::new(settings);
    let auth = Authorization {
        track: session.as_ref(),
        keeptrack: token.as_deref(),
        discos: esa.as_deref(),
        pipeline: None,
    };
    let cycle = tick(&path, live, auth, Lane::Catalogue)?;
    let archives = sweep::catalogue(&path, live)
        .unwrap_or_else(|_| json!({"failed":true,"reason":"archive_error"}));
    let book = crate::refresh::catalogue_book(settings, live)
        .unwrap_or_else(|_| json!({"failed":true,"reason":"projection_error"}));
    let mut report = summarize(&cycle, live, archives, book);
    report["credential_status"] = access::status(settings);
    Ok(report)
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let mut initial = Settings::load()?;
    let mut args = args.to_vec();
    let vault = if let Some(pos) = args.iter().position(|a| a == "--windows-vault") {
        args.remove(pos);
        true
    } else {
        false
    };
    #[cfg(not(windows))]
    if vault {
        return Err("--windows-vault requires Windows".into());
    }
    let prompt = if let Some(pos) = args.iter().position(|a| a == "--prompt") {
        args.remove(pos);
        if args.iter().any(|a| a == "--status") {
            return Err("use --dry-run with --prompt".into());
        }
        true
    } else {
        false
    };
    let mode = Mode::parse(&args, &initial)?;
    let live = !matches!(mode, Mode::Preview);
    if live
        && [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_BASE_DB",
            "SPACE_SAFETY_DATA_DIR",
        ]
        .iter()
        .all(|key| initial.get(key).is_none())
    {
        return Err("set an explicit database for catalogue refresh".into());
    }
    let path = initial.database();
    drop(diagnostics::open(&path)?);
    #[cfg(windows)]
    if vault {
        vault::load(&mut initial)?;
    }
    if prompt {
        access::prompt(&mut initial, vault && live)?;
        #[cfg(windows)]
        if vault && live {
            vault::save(&initial)?;
        }
    }
    let exe = std::env::current_exe()?;
    let started = exe.metadata()?.modified()?;
    loop {
        let settings = Settings::load()?;
        if settings.database() != path {
            return Err("database configuration changed".into());
        }
        if exe.metadata()?.modified()? != started {
            return Ok(());
        }
        // Keep a prompted account and password together even if the file changes.
        let active = if prompt || vault { &initial } else { &settings };
        let report = match round(active, live) {
            Ok(r) => r,
            Err(_) if matches!(mode, Mode::Loop(_)) => {
                json!({"scope":"catalogue","failed":true,"reason":"round_unavailable"})
            }
            Err(e) => return Err(e),
        };
        println!("{report}");
        let Mode::Loop(cap) = mode else {
            if report["failed"] == true {
                return Err("catalogue refresh incomplete".into());
            }
            return Ok(());
        };
        // One DISCOS page per pass. The normal planner checks deadlines and
        // throttling on each pass, and the archive lock is released during sleep.
        std::thread::sleep(if report["page_pending"] == true {
            Duration::from_secs(5)
        } else {
            cap
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_gates_and_scope() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        db.execute_batch("INSERT INTO data_sources(id,label,kind,format,refresh_minutes,enabled,created_at,updated_at) VALUES('public-satcat','','','',1440,0,'','');PRAGMA query_only=ON")?;
        let mut c = Cycle::read(&mut db, Authorization::default(), Lane::Catalogue)?;
        assert_eq!(c.rows.len(), 5);
        assert_eq!(
            c.rows
                .iter()
                .filter(|r| r["sync_block"] == "credentials_missing")
                .count(),
            3
        );
        let mut seen = vec![];
        c.execute(|ep| {
            seen.push(ep.id());
            Ok(json!({"status":"ok"}))
        });
        assert_eq!(seen, [Source::BookCat.id()]);
        let report = summarize(&c, true, json!({}), json!({}));
        assert_eq!(report["partial"], true);
        assert_eq!(report["failed"], false);
        assert_eq!(report["scope"], "catalogue");
        assert!(report.get("pipeline").is_none());
        Ok(())
    }

    #[test]
    fn incremental_results_and_unrelated_sources() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        let auth = Authorization {
            discos: Some("sample"),
            keeptrack: Some("sample"),
            ..Default::default()
        };
        let mut c = Cycle::read(&mut db, auth, Lane::Catalogue)?;
        assert_eq!(c.plans.len(), 4);
        c.execute(|ep| {
            assert!(selected(ep));
            Ok(if matches!(ep, Endpoint::Discos(_)) {
                json!({"status":"partial","next_page":2})
            } else {
                json!({"status":"unchanged"})
            })
        });
        let report = summarize(&c, true, json!({}), json!({}));
        assert_eq!(report["page_pending"], true);
        assert_eq!(report["failed"], false);
        assert_eq!(
            summarize(&c, false, json!({"invalid":["x"]}), json!({}))["failed"],
            true
        );
        assert_eq!(
            summarize(&c, true, json!({}), json!({"failed":true}))["failed"],
            true
        );
        for ep in [
            Endpoint::Track(space_track::Feed::Gp),
            Endpoint::Public(Source::Gp),
            Endpoint::Public(Source::BookOmm),
            Endpoint::Public(Source::Socrates),
        ] {
            assert!(!selected(ep));
        }
        assert!(selected(Endpoint::Track(space_track::Feed::Satcat)));
        Ok(())
    }
}
