#![forbid(unsafe_code)]
mod adapter;
mod archive_capture;
mod archive_dedupe;
mod batch;
mod candidates;
mod capture;
mod catalog_rebuild;
mod catalogue;
mod catalogue_object;
mod catalogue_snapshot;
mod classify;
mod comparison;
mod debris;
mod event_import;
mod field_audit;
mod overlap;
mod sources_load;
mod spacebook;
mod wide_build;
use spacesafety::{covariance, encounter, propagation};
mod diagnostics;
mod discos;
mod export_3le;
mod feeds;
mod fleet;
mod frames;
mod goes;
#[cfg(feature = "http")]
mod http;
mod itc;
mod keeptrack;
mod leo_sweep;
mod master;
mod norad;
mod observations;
mod pod;
mod public;
mod refresh;
mod scenario;
mod schedule;
#[cfg(any(feature = "http", feature = "worker"))]
mod screening_fault;
#[cfg(any(test, feature = "worker"))]
mod screening_schema;
mod sources_compare;
mod sources_refresh;
mod space_track;
mod store;
mod sync;
mod transport;
mod upstream;
mod utc;
mod weather;
#[cfg(feature = "worker")]
mod worker;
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
        ("satcat-sample", args) => classify::sample::run(args)?,
        ("leo-coverage", []) => fleet::run()?,
        ("leo-assessment", [id]) if id.bytes().all(|c| c.is_ascii_digit()) => {
            let norad = id.parse::<u32>()?;
            let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
            let tx = db.transaction()?;
            serde_json::to_value(spacesafety_catalogue::assessment::target_review(
                &tx,
                store::now_ms()?,
                norad,
            )?)?
        }
        ("leo-assessment", [mode]) if mode == "--positions" => {
            let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
            let tx = db.transaction()?;
            serde_json::to_value(spacesafety_catalogue::assessment::LeoPositions::read(
                &tx,
                store::now_ms()?,
            )?)?
        }
        ("leo-assessment", [mode]) if mode == "--preview" => {
            let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
            let tx = db.transaction()?;
            serde_json::to_value(spacesafety_catalogue::assessment::scene_preview(
                &tx,
                store::now_ms()?,
            )?)?
        }
        ("leo-assessment", []) => {
            let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
            let tx = db.transaction()?;
            serde_json::to_value(spacesafety_catalogue::assessment::read(
                &tx,
                store::now_ms()?,
            )?)?
        }
        ("catalogue-spacebook", args) => sources_load::book::run(args)?,
        ("catalogue-preferences", args) => catalogue_snapshot::preferences::run(args)?,
        ("catalogue-build", args) => catalogue_snapshot::run(args, true)?,
        ("catalogue-report", args) => catalogue_snapshot::run(args, false)?,
        ("catalogue-object", args) => catalogue_object::run(args)?,
        ("catalogue-source", [site, key]) => catalogue_object::source(site, key, false)?,
        ("catalogue-source", [site, key, flag]) if flag == "--details" => {
            catalogue_object::source(site, key, true)?
        }
        ("catalogue-pending", args) => catalogue_object::coverage::pending::run(args)?,
        ("catalogue-overlap", args) => overlap::run(args)?,
        ("catalogue-elements", args) => catalogue_object::coverage::elements::run(args)?,
        ("sources-compare", args) => sources_compare::run(args)?,
        ("sources-refresh", args) => sources_refresh::run(args)?,
        ("catalogue-hbr", []) => catalogue_object::coverage::hbr::run()?,
        ("catalogue-coverage", []) => catalogue_object::coverage::run()?,
        ("catalogue-verify", []) => field_audit::verify::run()?,
        ("catalogue-fields", []) => field_audit::run()?,
        ("supplement-candidates", args) => catalogue_object::coverage::supplement::run(args)?,
        ("catalogue-compare", args) => comparison::run(args)?,
        ("catalogue-classify", args) => classify::run(args)?,
        #[cfg(feature = "http")]
        ("sync-models", args) => http::models::sync::run(args)?,
        #[cfg(feature = "worker")]
        ("scheduler", args) => worker::ledger::local::scheduler::run(args)?,
        #[cfg(feature = "worker")]
        ("screen-catalog", args) => worker::ledger::local::sweep::run(args)?,
        #[cfg(feature = "worker")]
        ("probe-screen", args) => worker::ledger::local::sweep::probe::run(args)?,
        #[cfg(feature = "worker")]
        ("screen-parallel", args) => worker::ledger::local::sweep::parallel(args)?,
        #[cfg(feature = "worker")]
        ("screen-sharded", args) => worker::ledger::local::sweep::shards::run(args)?,
        #[cfg(feature = "worker")]
        ("screen-next", []) => worker::ledger::local::run(None)?,
        #[cfg(feature = "worker")]
        ("screen-next", [flag, key]) if flag == "--apply" => worker::ledger::local::run(Some(key))?,
        ("trajectory-upload", [operator]) => feeds::upload::run(operator, None)?,
        ("trajectory-upload", [operator, flag, id]) if flag == "--apply" => {
            feeds::upload::run(operator, Some(id))?
        }
        ("trajectory-upload", _) => {
            return Err("expected operator ID and optional --apply UUID".into());
        }
        ("candidate-review", []) => candidates::run(false)?,
        ("candidate-review", [option]) if option == "--apply" => candidates::run(true)?,
        ("import-environment", [sw, eop]) => store::import(&read(sw)?, &read(eop)?)?,
        ("sync-public", [only, key, wait])
            if only == "--only" && key == "gp" && wait == "--wait-due" =>
        {
            public::wait_gp()?
        }
        ("sync-public", []) => public::run(None)?,
        ("sync-public", [only, arg]) if only == "--only" => public::run(Some(arg))?,
        ("sync-environment", []) => sync::run()?,
        ("goes-brf", [x, y, z]) => goes::geometry([number(x)?, number(y)?, number(z)?])?,
        ("propagate-covariance", [path]) => adapter::run(&read(path)?)?,
        ("itc-closest", [a, b]) => itc::closest(a, b, None)?,
        ("itc-closest", [a, b, r]) => itc::closest(a, b, Some(number(r)?))?,
        ("wide-build", options) => wide_build::run(options)?,
        ("sources-download", options) => schedule::download::run(options)?,
        ("archive-retention", options) => archive_dedupe::retention::run(options)?,
        ("archive-dedupe", options) => archive_dedupe::run(options)?,
        ("ingest-events", options) => event_import::run(options)?,
        ("sources-load", options) => sources_load::run(options)?,
        ("master-build", options) => master::run(options)?,
        ("catalog-rebuild", options) => catalog_rebuild::run(options)?,
        ("ingest-tle", options) => space_track::ingest::run(options)?,
        ("export-omm", options) => space_track::export::run(options)?,
        ("export-3le", options) => export_3le::run(options)?,
        ("itc-import", options) => itc::archive::run(options)?,
        ("itc-batch", options) => itc::archive::ingest(options)?,
        ("itc-cache", options) => itc::archive::ingest_cache(options)?,
        ("norad-backfill", options) => norad::run(options)?,
        ("migrate-trajectories", options) => feeds::repair::run(options)?,
        ("fetch-ephemeris", options) => itc::archive::fetch_manifest(options)?,
        ("probe-manifest", options) => itc::archive::probe_manifest(options)?,
        ("itc-screen", options) => batch::run(options)?,
        ("itrf-to-gcrs", [epoch, x, y, z, vx, vy, vz]) => frames::convert(
            epoch,
            propagation::State {
                r: [number(x)?, number(y)?, number(z)?],
                v: [number(vx)?, number(vy)?, number(vz)?],
            },
        )?,
        ("itc-backtest", []) => itc::backtest()?,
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
            if sw == "--db" {
                store::atmosphere(date, geo, extra)?
            } else {
                weather::atmosphere(&read(sw)?, date, geo, extra)?
            }
        }
        _ => scenario::evaluate(cmd, a)?,
    };
    Ok(
        json!({"spacesafety":env!("CARGO_PKG_VERSION"),"spaceenv":env!("SPACEENV_VERSION"),"spaceenv_commit":env!("SPACEENV_COMMIT"),"command":cmd,"result":output}),
    )
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [cmd, rest @ ..] = args.as_slice()
        && cmd == "sync-space-track"
    {
        return space_track::run(rest);
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && cmd == "sync-spacebook"
    {
        return spacebook::run(rest);
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && cmd == "sync-debris"
    {
        return debris::run(rest);
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && cmd == "sync-discos"
    {
        return discos::run(rest);
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && matches!(
            cmd.as_str(),
            "sync-keeptrack" | "sync-keeptrack-feeds" | "sync-socrates"
        )
    {
        return keeptrack::run(cmd, rest);
    }
    if let [cmd, rest @ ..] = args.as_slice() {
        if cmd == "schedule-keepalive" {
            return refresh::keepalive::run(rest);
        }
        if cmd == "sync-supgp" {
            return public::supplement::run(rest);
        }
        if cmd == "leo-sweep" {
            return leo_sweep::run(rest);
        }
        if cmd == "pod-validate" {
            return pod::run(rest);
        }
        if cmd == "daily-refresh" {
            return refresh::run(true, rest);
        }
        if cmd == "data-schedule" && rest.first().is_some_and(|a| a == "--catalogue") {
            return schedule::catalogue::run(&rest[1..]);
        }
        if cmd == "data-schedule" && rest.first().is_some_and(|a| a == "--archive") {
            return refresh::run(false, &rest[1..]);
        }
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && cmd == "data-schedule"
    {
        return schedule::run(rest);
    }
    if let [cmd, rest @ ..] = args.as_slice()
        && matches!(cmd.as_str(), "data-health" | "data-inventory")
    {
        return diagnostics::run(cmd, rest);
    }
    #[cfg(feature = "http")]
    if args == ["serve-web"] {
        return http::web::serve();
    }
    #[cfg(feature = "http")]
    if args == ["serve-api"] || args == ["serve-api", "--write"] {
        return http::serve(args.len() == 2);
    }
    if let [command, a, b] = args.as_slice()
        && command == "stored-screen"
    {
        println!("{}", feeds::screen(a, b)?);
        return Ok(());
    }
    #[cfg(feature = "worker")]
    if args == ["replay-itc-jobs"] {
        return worker::ledger::replay();
    }
    #[cfg(feature = "worker")]
    if args == ["coordinate-itc"] {
        return worker::coordinator::run(None);
    }
    #[cfg(feature = "worker")]
    if let [command, ids @ ..] = args.as_slice()
        && command == "coordinate-stored"
    {
        return worker::coordinator::run(Some(ids));
    }
    #[cfg(feature = "worker")]
    if let [command, path, ids @ ..] = args.as_slice()
        && command == "coordinate-new"
    {
        return worker::coordinator::create(path, (!ids.is_empty()).then_some(ids));
    }
    #[cfg(feature = "worker")]
    if let [command, path] = args.as_slice()
        && command == "coordinate-resume"
    {
        return worker::coordinator::resume(path);
    }
    #[cfg(feature = "worker")]
    if args == ["worker"] {
        return worker::run();
    }
    if args == ["sync-public", "--watch"] {
        drop(public::open()?);
        let refresh = |group: &str| {
            if let Err(err) = execute(&["sync-public".into(), "--only".into(), group.into()]) {
                eprintln!("Refresh failed: {err}")
            }
            std::time::Duration::from_secs(300)
        };
        return schedule::watch(move || refresh("observations"), || refresh("bulk"));
    }
    if args == ["sync-environment", "--watch"] {
        drop(store::open()?);
        loop {
            if let Err(err) = execute(&args[..1]) {
                eprintln!("Refresh failed: {err}")
            }
            std::thread::sleep(std::time::Duration::from_secs(900));
        }
    }
    execute(&args)
}
fn execute(args: &[String]) -> Result<()> {
    let response = run(args)?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    if matches!(
        response["command"].as_str(),
        Some("itc-batch" | "itc-cache")
    ) && response["result"]["failed"] != 0
    {
        return Err("one or more ITC deliveries failed".into());
    }
    if response["command"] == "probe-manifest" && response["result"]["verified"] != true {
        return Err("manifest sample not verified".into());
    }
    if response["command"] == "sources-download" && response["result"]["failed"] == true {
        return Err("archive refresh incomplete".into());
    }
    if response["command"] == "sources-download"
        && response["result"]["invalid"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    {
        return Err("invalid download ledger".into());
    }
    if response["command"] == "ingest-events" && response["result"]["audit"]["passed"] == false {
        return Err("event data audit failed".into());
    }
    if (response["command"] == "sync-environment" || response["command"] == "sync-public")
        && response["result"].as_object().is_some_and(|rows| {
            rows.values()
                .any(|r| matches!(r["status"].as_str(), Some("failed" | "retry_later")))
        })
    {
        return Err("one or more sources failed; see per-source status".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
