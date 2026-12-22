use super::*;
use rusqlite::{TransactionBehavior, params};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    hour: String,
    day: String,
    hour_count: i64,
    day_count: i64,
}
impl Usage {
    fn read(db: Option<&Connection>, dir: &Path, utc: &str) -> Result<(Self, bool)> {
        let mut old = None;
        if let Some(db) = db
            && db.table_exists(None, "budget")?
        {
            old = db
                .query_row(
                    "SELECT hour,day,hourCount,dayCount FROM budget WHERE id=1",
                    [],
                    |r| {
                        Ok(Self {
                            hour: r.get(0)?,
                            day: r.get(1)?,
                            hour_count: r.get(2)?,
                            day_count: r.get(3)?,
                        })
                    },
                )
                .optional()?;
        }
        let file = dir.join("space-track-budget.json");
        if old.is_none() && file.try_exists()? {
            if fs::metadata(&file)?.len() > 65536 {
                return Err("oversized budget".into());
            }
            old = Some(serde_json::from_slice(&fs::read(file)?)?);
        }
        let mut current = Self {
            hour: utc[..13].into(),
            day: utc[..10].into(),
            hour_count: 0,
            day_count: 0,
        };
        let Some(prev) = old else {
            return Ok((current, false));
        };
        if prev.hour.len() != 13
            || prev.day.len() != 10
            || prev.hour.get(..10) != Some(prev.day.as_str())
            || prev.hour.as_bytes()[10] != b'T'
            || crate::utc::timestamp(&format!("{}:00:00Z", prev.hour)).is_err()
            || ![prev.hour_count, prev.day_count]
                .into_iter()
                .all(|x| (0..=9_007_199_254_740_991).contains(&x))
        {
            return Err("invalid Space-Track budget".into());
        }
        if prev.hour == current.hour {
            current.hour_count = prev.hour_count
        }
        if prev.day == current.day {
            current.day_count = prev.day_count
        }
        Ok((current, true))
    }
}
pub(super) fn summary(dir: &Path, utc: &str, hourly: i64, daily: i64) -> Result<Value> {
    let path = dir.join("space-track-budget.sqlite");
    let db = path.try_exists()?.then(|| open(&path)).transpose()?;
    let (usage, recorded) = Usage::read(db.as_ref(), dir, utc)?;
    let (h, d) = (usage.hour_count, usage.day_count);
    Ok(
        json!({"hourCount":h,"dayCount":d,"hourly":hourly,"daily":daily,"recorded":recorded,"exhausted":h>=hourly||d>=daily}),
    )
}
pub(crate) struct Budget {
    pub(crate) dir: PathBuf,
    pub(crate) hourly: i64,
    pub(crate) daily: i64,
}
impl Budget {
    pub(crate) fn new(config: &Settings) -> Self {
        let limit = |name, default| {
            config
                .get(name)
                .and_then(|x| x.parse::<i64>().ok())
                .filter(|x| (1..=9_007_199_254_740_991).contains(x))
                .unwrap_or(default)
        };
        let path = config
            .get("SPACE_SAFETY_ST_BUDGET_DIR")
            .unwrap_or_else(|| "data".into());

        Self {
            dir: path.into(),
            hourly: limit("SPACE_SAFETY_ST_HOURLY_LIMIT", 60),
            daily: limit("SPACE_SAFETY_ST_DAILY_LIMIT", 1500),
        }
    }
    pub(crate) fn charge(&self, block: bool) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut db = Connection::open(self.dir.join("space-track-budget.sqlite"))?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS budget (id INTEGER PRIMARY KEY CHECK(id=1),hour TEXT,day TEXT,hourCount INTEGER,dayCount INTEGER)")?;
        let now = store::utc(&tx, store::now_ms()?)?;
        let (mut u, _) = Usage::read(Some(&tx), &self.dir, &now)?;
        if block {
            u.hour_count = u.hour_count.max(self.hourly)
        } else {
            if u.hour_count >= self.hourly || u.day_count >= self.daily {
                return Err("budget exhausted".into());
            }
            u.hour_count += 1;
            u.day_count += 1;
        }
        if tx.execute(
            "INSERT OR REPLACE INTO budget(id,hour,day,hourCount,dayCount) VALUES(1,?,?,?,?)",
            params![u.hour, u.day, u.hour_count, u.day_count],
        )? != 1
        {
            return Err("budget write failed".into());
        }
        tx.commit()?;
        Ok(())
    }
}
pub(super) fn status(config: &Settings, utc: &str) -> Result<Value> {
    let b = Budget::new(config);
    summary(&b.dir, utc, b.hourly, b.daily)
}
