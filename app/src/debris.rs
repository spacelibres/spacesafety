//! Explicit per-group CelesTrak downloads. Do not replace the active GP snapshot.
use crate::{
    Result, diagnostics,
    public::{self, Source},
    schedule::Endpoint,
    store,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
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
    let (live, groups) = match args {
        [flag] if flag == "--status" => (false, Group::ALL.to_vec()),
        [flag] if flag == "--once" => (true, Group::ALL.to_vec()),
        [flag, key] if flag == "--only" => (
            true,
            vec![
                Group::ALL
                    .into_iter()
                    .find(|g| g.key() == key)
                    .ok_or("unknown debris group")?,
            ],
        ),
        _ => return Err("expected sync-debris --status | --once | --only GROUP".into()),
    };
    let path = diagnostics::Settings::load()?.database();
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
        diagnostics::open(&path)?
    };
    let mut report = json!({});
    let mut failed = false;
    for group in groups {
        let src = Source::Debris(group);
        let endpoint = Endpoint::Public(src);
        let plan = endpoint.plan(&db, store::now_ms()?)?;
        let result = if live && !failed && plan.status == "due" {
            public::poll(&mut db, src)?
        } else {
            Value::Null
        };
        if live
            && (plan.status == "retry_later"
                || result["status"] == "failed"
                || result["status"] == "retry_later")
        {
            failed = true
        }
        let mut row = endpoint.plan(&db, store::now_ms()?)?.row(&db)?;
        row["result"] = result;
        report[group.key()] = row;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failed {
        return Err("debris refresh stopped; inspect group status before retrying".into());
    }
    Ok(())
}
