//! Explicit per-group CelesTrak downloads. Do not replace the active GP snapshot.
use crate::{
    Result, diagnostics,
    public::{self, Source},
    schedule::Endpoint,
    store,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::time::Duration;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Fengyun,
    Iridium,
    Cosmos,
}
impl Group {
    pub const ALL: [Self; 3] = [Self::Fengyun, Self::Iridium, Self::Cosmos];
    pub fn key(self) -> &'static str {
        match self {
            Self::Fengyun => "fengyun-1c-debris",
            Self::Iridium => "iridium-33-debris",
            Self::Cosmos => "cosmos-2251-debris",
        }
    }
    pub fn table(self) -> &'static str {
        match self {
            Self::Fengyun => "ct_fengyun",
            Self::Iridium => "ct_iridium",
            Self::Cosmos => "ct_cosmos",
        }
    }
    pub fn launch(self) -> &'static str {
        match self {
            Self::Fengyun => "1999-025",
            Self::Iridium => "1997-051",
            Self::Cosmos => "1993-036",
        }
    }
    pub fn url(self) -> &'static str {
        match self {
            Self::Fengyun => {
                "https://celestrak.org/NORAD/elements/gp.php?GROUP=fengyun-1c-debris&FORMAT=csv"
            }
            Self::Iridium => {
                "https://celestrak.org/NORAD/elements/gp.php?GROUP=iridium-33-debris&FORMAT=csv"
            }
            Self::Cosmos => {
                "https://celestrak.org/NORAD/elements/gp.php?GROUP=cosmos-2251-debris&FORMAT=csv"
            }
        }
    }
}
pub(crate) fn prepare(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let mut view = String::from("CREATE VIEW IF NOT EXISTS ct_all_gp AS SELECT * FROM ct_gp");
    for g in Group::ALL {
        let table = g.table();
        tx.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {table} AS SELECT * FROM ct_gp WHERE 0;
            CREATE UNIQUE INDEX IF NOT EXISTS {table}_id ON {table}(norad);"
        ))?;
        view.push_str(&format!(
            " UNION ALL SELECT d.* FROM {table} d JOIN ct_satcat s USING(norad)
            WHERE s.kind='DEB' AND s.intl=d.intl AND substr(d.intl,1,8)='{}'
            AND NOT EXISTS(SELECT 1 FROM ct_gp a WHERE a.norad=d.norad)",
            g.launch()
        ));
    }
    tx.execute_batch(&view)?;
    tx.commit()?;
    Ok(())
}
pub(crate) fn relation(db: &Connection) -> rusqlite::Result<&'static str> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='view' AND name='ct_all_gp')",
        [],
        |r| r.get(0),
    )?;
    Ok(if exists { "ct_all_gp" } else { "ct_gp" })
}
pub fn run(args: &[String]) -> Result<()> {
    let looping = matches!(args,[flag] if flag=="--loop");
    let (live, groups) = match args {
        [flag] if flag == "--status" => (false, Group::ALL.to_vec()),
        [flag] if flag == "--once" || looping => (true, Group::ALL.to_vec()),
        [flag, key] if flag == "--only" => (
            true,
            vec![
                Group::ALL
                    .into_iter()
                    .find(|g| g.key() == key)
                    .ok_or("unknown debris group")?,
            ],
        ),
        _ => return Err("expected sync-debris --status | --once | --only GROUP | --loop".into()),
    };
    let settings = diagnostics::Settings::load()?;
    if looping
        && [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_BASE_DB",
            "SPACE_SAFETY_DATA_DIR",
        ]
        .iter()
        .all(|key| settings.get(key).is_none())
    {
        return Err("set an explicit database for scheduled debris refresh".into());
    }
    let path = settings.database();
    loop {
        let delay = cycle(&path, live, looping, &groups)?;
        if !looping {
            return Ok(());
        }
        std::thread::sleep(delay);
    }
}

fn cycle(path: &std::path::Path, live: bool, looping: bool, groups: &[Group]) -> Result<Duration> {
    let mut db = if live {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        if !db.table_exists(None, "ct_satcat")?
            || !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM ct_satcat WHERE kind='DEB')",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err("sync SATCAT before debris".into());
        }
        public::prepare(&db)?;
        prepare(&db)?;
        db
    } else {
        diagnostics::open(path)?
    };
    let batch = refresh(&mut db, groups, live, looping, public::poll)?;
    println!("{}", serde_json::to_string_pretty(&batch.report)?);
    if batch.failed {
        return Err("debris refresh stopped; inspect group status before retrying".into());
    }
    Ok(batch.delay)
}

struct Batch {
    report: Value,
    failed: bool,
    delay: Duration,
}

fn refresh(
    db: &mut Connection,
    groups: &[Group],
    live: bool,
    looping: bool,
    mut poll: impl FnMut(&mut Connection, Source) -> Result<Value>,
) -> Result<Batch> {
    // A failed last request requires manual inspection, even across restarts
    // and after the normal two-hour cooldown has elapsed.
    let mut failed = false;
    let mut blocked = Vec::new();
    if db.table_exists(None, "data_sources")? {
        for &group in groups {
            if db.query_row("SELECT EXISTS(SELECT 1 FROM data_sources WHERE enabled=1 AND id=? AND last_error IS NOT NULL)",[Source::Debris(group).id()],|row|row.get::<_,bool>(0))? {
                blocked.push(group);
            }
        }
        failed = looping && !blocked.is_empty();
    }
    let mut delay = Duration::from_secs(7200);
    let mut report = json!({});
    for &group in groups {
        let src = Source::Debris(group);
        let endpoint = Endpoint::Public(src);
        let plan = endpoint.plan(db, store::now_ms()?)?;
        let result = if live && !failed && plan.status == "due" {
            poll(db, src)?
        } else {
            Value::Null
        };
        if live
            && (plan.status == "retry_later"
                || (!result.is_null()
                    && !matches!(
                        result["status"].as_str(),
                        Some("ok" | "unchanged" | "disabled" | "not_due" | "running")
                    )))
        {
            failed = true
        }
        let now = store::now_ms()?;
        let after = endpoint.plan(db, now)?;
        if let Some(next) = after.next_ms() {
            delay = delay.min(Duration::from_millis(
                next.saturating_sub(now).max(60_000) as u64
            ));
        }
        let mut row = after.row(db)?;
        if blocked.contains(&group) && (looping || !live) {
            row["sync_block"] = json!("review_required");
        }
        row["result"] = if looping && !result.is_null() {
            json!({"status":result["status"],"processed":result["processed"],"wire_bytes":result["wire_bytes"]})
        } else {
            result
        };
        report[group.key()] = row;
    }
    Ok(Batch {
        report,
        failed,
        delay,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automated_cycle_stops_and_requires_manual_recovery() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        let mut calls = 0;
        let batch = refresh(&mut db, &Group::ALL, true, true, |_, _| {
            calls += 1;
            Ok(json!({"status":"failed","error":"private diagnostics"}))
        })?;
        assert!(batch.failed && calls == 1);
        assert!(!batch.report.to_string().contains("private"));
        db.execute_batch("INSERT INTO data_sources(id,label,kind,format,created_at,updated_at,last_attempt_at,last_error)
    VALUES('public-cosmos-2251-debris','x','public','csv','a','b','2020-01-01T00:00:00Z','request failed')")?;
        let stop = refresh(&mut db, &Group::ALL, true, true, |_, _| {
            panic!("must preflight all groups")
        })?;
        assert!(stop.failed);
        assert_eq!(
            stop.report[Group::Cosmos.key()]["sync_block"],
            "review_required"
        );
        let manual = refresh(&mut db, &[Group::Cosmos], true, false, |_, _| {
            Ok(json!({"status":"ok"}))
        })?;
        assert_eq!(manual.report[Group::Cosmos.key()]["result"]["status"], "ok");
        Ok(())
    }
    #[test]
    fn scheduled_cycle_respects_manual_claims() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        let now = store::now_ms()?;
        for group in Group::ALL {
            db.execute(
                "INSERT INTO public_sync(feed,checked) VALUES(?,?)",
                rusqlite::params![group.key(), now],
            )?;
        }
        let batch = refresh(&mut db, &Group::ALL, true, true, |_, _| {
            panic!("duplicate request")
        })?;
        assert!(!batch.failed && (7100..=7200).contains(&batch.delay.as_secs()));
        Ok(())
    }
}
