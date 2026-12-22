use super::*;

fn read(dir: &Path) -> Result<Option<Value>> {
    let path = dir.join("space-track-budget.sqlite");
    if path.try_exists()? {
        let db = open(&path)?;
        if db.table_exists(None, "budget")? {
            let state=db.query_row("SELECT hour,day,hourCount,dayCount FROM budget WHERE id=1",[],|r|Ok(json!({"hour":r.get::<_,String>(0)?,"day":r.get::<_,String>(1)?,"hourCount":r.get::<_,i64>(2)?,"dayCount":r.get::<_,i64>(3)?}))).optional()?;
            if state.is_some() {
                return Ok(state);
            }
        }
    }
    let file = dir.join("space-track-budget.json");
    if !file.try_exists()? {
        return Ok(None);
    }
    if fs::metadata(&file)?.len() > 65536 {
        return Err("oversized budget".into());
    }
    Ok(Some(serde_json::from_slice(&fs::read(file)?)?))
}
pub(super) fn summary(dir: &Path, utc: &str, hourly: i64, daily: i64) -> Result<Value> {
    let state = read(dir)?;
    let usage = |key: &str, now: &str| -> Result<i64> {
        let Some(v) = &state else { return Ok(0) };
        let used = v[format!("{key}Count")]
            .as_i64()
            .filter(|x| (0..=9_007_199_254_740_991).contains(x))
            .ok_or("invalid Space-Track budget")?;
        Ok(if v[key].as_str().ok_or("invalid budget window")? == now {
            used
        } else {
            0
        })
    };
    let h = usage("hour", &utc[..13])?;
    let d = usage("day", &utc[..10])?;
    Ok(
        json!({"hourCount":h,"dayCount":d,"hourly":hourly,"daily":daily,"recorded":state.is_some(),"exhausted":h>=hourly||d>=daily}),
    )
}
pub(super) fn status(config: &Settings, utc: &str) -> Result<Value> {
    let limit = |name, default| {
        config
            .get(name)
            .and_then(|x| x.parse::<i64>().ok())
            .filter(|x| *x > 0)
            .unwrap_or(default)
    };
    let path = config
        .get("SPACE_SAFETY_ST_BUDGET_DIR")
        .unwrap_or_else(|| "data".into());
    summary(
        Path::new(&path),
        utc,
        limit("SPACE_SAFETY_ST_HOURLY_LIMIT", 60),
        limit("SPACE_SAFETY_ST_DAILY_LIMIT", 1500),
    )
}
