use super::*;
use std::collections::BTreeMap;

const TABLES: &[(&str, &str)] = &[
    ("space_track_gp", "Space-Track GP"),
    ("space_track_satcat", "Space-Track SATCAT"),
    ("satcat", "合并 SATCAT"),
    ("discos_objects", "DISCOS 对象"),
    ("keeptrack_object", "KeepTrack 对象"),
    ("space_track_cdm_public", "公开 CDM"),
    ("space_track_decay", "Space-Track 再入消息"),
    ("space_track_boxscore", "Space-Track 国家和组织统计"),
    ("launch_site", "Space-Track 发射场"),
    ("space_track_tip", "再入预报"),
    ("socrates_event", "SOCRATES 交会"),
    ("master_object", "主表对象"),
    ("object_field_claim", "字段声明"),
    ("trajectories", "星历索引"),
    ("object_sources", "各源轨道元素"),
    ("master_element_set", "规范星历"),
    ("derived_state", "派生值"),
    ("ct_satcat", "CelesTrak SATCAT"),
    ("ct_gp", "CelesTrak GP"),
    ("ct_fengyun", "FENGYUN 1C GP"),
    ("ct_iridium", "IRIDIUM 33 GP"),
    ("ct_cosmos", "COSMOS 2251 GP"),
    ("sb_catalogue", "Spacebook SATCAT"),
    ("sb_omm", "Spacebook OMM"),
    ("sl_index", "Starlink 编号"),
    ("itc_origins", "ITC 来源"),
    ("observation_feed", "观测来源"),
    ("space_weather", "空间天气"),
    ("earth_orientation", "地球定向参数"),
];
fn threshold(id: &str) -> i64 {
    if id.starts_with("space-track-cdm") {
        180
    } else if id.starts_with("space-track-gp")
        || id.starts_with("spacebook-xp")
        || matches!(id, "spacebook-omm-json" | "spacebook-omm-kvn")
    {
        300
    } else if id.starts_with("space-track-tip") {
        1560
    } else {
        match id {
            "public-radio" | "public-solar" => 10,
            "public-manifest" | "public-gp" => 240,
            "public-spacebook-omm" => 480,
            _ if id.ends_with("-debris") => 240,
            "public-socrates" => 960,
            _ => 1800,
        }
    }
}
struct Endpoint {
    enabled: bool,
    interval: i64,
    status: String,
    attempt: Option<i64>,
    confirmed: Option<i64>,
    updated: Option<i64>,
    received: Option<i64>,
    records: Option<i64>,
    bytes: Option<i64>,
    failed: bool,
    reason: Option<String>,
    finished: Option<i64>,
}
impl Default for Endpoint {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: 0,
            status: "never".into(),
            attempt: None,
            confirmed: None,
            updated: None,
            received: None,
            records: None,
            bytes: None,
            failed: false,
            reason: None,
            finished: None,
        }
    }
}
impl Endpoint {
    fn row(&self, db: &Connection, id: &str, now: i64) -> Result<Value> {
        let limit = if id.starts_with("public-") {
            threshold(id).max(self.interval)
        } else {
            threshold(id)
        };
        let mut issues = vec![];
        if self.enabled {
            if self.failed {
                issues.push("error")
            }
            if !matches!(
                self.status.as_str(),
                "ok" | "unchanged" | "running" | "never" | "snapshot_only"
            ) {
                issues.push("failed")
            }
            if self.status == "never" {
                issues.push("no_attempt")
            } else if self.status == "snapshot_only" {
                issues.push("no_fetch_history")
            } else if self.attempt.is_none()
                || (self.status != "running" && self.finished.is_none())
                || self
                    .finished
                    .zip(self.attempt)
                    .is_some_and(|(end, start)| end < start)
            {
                issues.push("invalid_time")
            }
            let running_limit = if id == "public-socrates" {
                crate::public::SOCRATES_SECONDS as i64 * 1000
            } else {
                300000
            };
            if self.status == "running"
                && self
                    .attempt
                    .is_some_and(|v| now.saturating_sub(v) > running_limit)
            {
                issues.push("long_running")
            }
            if self.confirmed.is_none() {
                issues.push("unconfirmed")
            } else if self
                .confirmed
                .is_some_and(|v| now.saturating_sub(v) > limit.saturating_mul(60000))
            {
                issues.push("stale")
            }
            if [
                self.attempt,
                self.finished,
                self.confirmed,
                self.updated,
                self.received,
            ]
            .into_iter()
            .flatten()
            .any(|v| v > now)
            {
                issues.push("future_time")
            }
        }
        let stamp = |v: Option<i64>| v.and_then(|ms| store::utc(db, ms).ok());
        Ok(
            json!({"id":id,"enabled":self.enabled,"status":self.status,"failureReason":self.reason,"lastAttempt":stamp(self.attempt),"lastFinished":stamp(self.finished),"lastConfirmed":stamp(self.confirmed),
          "lastUpdate":stamp(self.updated),"snapshotReceived":stamp(self.received),"records":self.records,"bytes":self.bytes,
          "ageMinutes":self.confirmed.map(|ms|now.saturating_sub(ms)/60000),"thresholdMinutes":limit,"issues":issues}),
        )
    }
}
fn sources(db: &Connection) -> Result<BTreeMap<String, Endpoint>> {
    let mut map = BTreeMap::<String, Endpoint>::new();
    for scheduled in crate::schedule::Endpoint::all() {
        map.entry(scheduled.id()).or_default();
    }
    if db.table_exists(None, "data_sources")? {
        let mut q = db.prepare("SELECT id,enabled,refresh_minutes FROM data_sources")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let e = map.entry(r.get(0)?).or_default();
            e.enabled = r.get(1)?;
            e.interval = r.get(2)?;
        }
    }
    if db.table_exists(None, "source_fetches")? {
        // Keep error bodies out of the report. A successful HTTP status with an error
        // must never advance either confirmation or content freshness.
        let mut q=db.prepare("WITH attempts AS (
          SELECT source_id,status,records,bytes,coalesce(error,'')<>'' AS bad,
          CASE error WHEN 'timeout: global' THEN 'timeout_global' WHEN 'timeout: per read' THEN 'timeout_read' END AS reason,
          round((julianday(started_at)-2440587.5)*86400000) AS started,
          round((julianday(finished_at)-2440587.5)*86400000) AS finished,
          row_number() OVER(PARTITION BY source_id ORDER BY seq DESC,started_at DESC,id DESC) AS rn
          FROM source_fetches)
          SELECT source_id,max(CASE WHEN rn=1 THEN status END),max(CASE WHEN rn=1 THEN records END),
          max(CASE WHEN rn=1 THEN bytes END),max(CASE WHEN rn=1 THEN bad END),
          cast(max(CASE WHEN rn=1 THEN started END) AS INTEGER),
          cast(max(CASE WHEN NOT bad AND status IN ('ok','unchanged') THEN finished END) AS INTEGER),
          cast(max(CASE WHEN NOT bad AND status='ok' THEN finished END) AS INTEGER),cast(max(CASE WHEN rn=1 THEN finished END) AS INTEGER)
          ,max(CASE WHEN rn=1 THEN reason END)
          FROM attempts GROUP BY source_id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let e = map.entry(r.get(0)?).or_default();
            e.status = r.get(1)?;
            e.records = r.get(2)?;
            e.bytes = r.get(3)?;
            e.failed = r.get(4)?;
            e.attempt = r.get(5)?;
            e.confirmed = r.get(6)?;
            e.updated = r.get(7)?;
            e.finished = r.get(8)?;
            e.reason = r.get(9)?;
        }
    }
    if db.table_exists(None, "discos_work")? && db.table_exists(None, "data_sources")? {
        let mut q=db.prepare("SELECT w.source,CAST(round((julianday(d.last_attempt_at)-2440587.5)*86400000) AS INTEGER) FROM discos_work w JOIN data_sources d ON w.source=d.id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            if let Some(e) = map.get_mut(&r.get::<_, String>(0)?)
                && e.status == "running"
            {
                e.attempt = r.get(1)?;
            }
        }
    }
    for (table, sql) in [
        ("public_sync", "SELECT feed,received FROM public_sync"),
        (
            "observation_feed",
            "SELECT source,received_at FROM observation_feed",
        ),
    ] {
        if db.table_exists(None, table)? {
            let mut q = db.prepare(sql)?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let id = format!("public-{}", r.get::<_, String>(0)?);
                let entry = map.entry(id).or_default();
                entry.received = r.get(1)?;
                if entry.status == "never" && entry.received.is_some() {
                    entry.status = "snapshot_only".into()
                }
            }
        }
    }
    Ok(map)
}
pub(super) fn endpoints(db: &Connection, now: i64) -> Result<Value> {
    let utc = store::utc(db, now)?;
    let mut entries = Vec::new();
    for (id, e) in sources(db)? {
        entries.push(e.row(db, &id, now)?)
    }
    let issues = entries.iter().filter(|e| e["issues"] != json!([])).count();
    let mut tables = vec![];
    for &(table, label) in TABLES {
        let rows = count(db, table)?;
        let from = match table {
            "trajectories" => Some("ingest:tle"),
            "object_sources" => Some("sources:refresh"),
            "master_element_set" | "derived_state" => Some("master:build"),
            _ => None,
        };
        tables.push(json!({"table":table,"label":label,"rows":rows,"from":from}))
    }
    Ok(json!({"utc":utc,"endpoints":entries,"problems":issues,"tables":tables}))
}
pub(super) fn report(db: &Connection, now: i64, config: &Settings) -> Result<Value> {
    let mut v = endpoints(db, now)?;
    v["budget"] = budget::status(config, &store::utc(db, now)?)?;
    Ok(v)
}
pub(super) fn print(v: &Value, verbose: bool) {
    let sources = v["endpoints"].as_array().unwrap();
    println!(
        "{}  数据源健康  {} / {} 项需要核查",
        show(&v["utc"]),
        v["problems"],
        sources.len()
    );
    for e in sources {
        if !verbose && e["issues"] == json!([]) && e["enabled"] == true && e["status"] != "running"
        {
            continue;
        }
        let status = if e["enabled"] == false {
            "停用".into()
        } else {
            match e["status"].as_str() {
                Some("never") => "未抓取".into(),
                Some("snapshot_only") => "仅有快照".into(),
                Some("ok") => "已更新".into(),
                Some("unchanged") => "未变化".into(),
                Some("running") => "抓取中".into(),
                _ => show(&e["status"]),
            }
        };
        println!(
            "{}  {}  记录 {}  最近尝试 {}  {}",
            show(&e["id"]),
            status,
            show(&e["records"]),
            show(&e["lastAttempt"]),
            e["issues"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .map(|issue| match issue {
                    "no_attempt" => "没有抓取记录",
                    "no_fetch_history" => "缺少抓取日志",
                    "failed" => "抓取失败",
                    "error" => "响应带有错误",
                    "unconfirmed" => "尚未确认成功",
                    "stale" => "确认已过期",
                    "future_time" => "时间在未来",
                    "invalid_time" => "抓取时间无效",
                    "long_running" => "抓取已超过五分钟",
                    _ => issue,
                })
                .collect::<Vec<_>>()
                .join(" · ")
        );
        println!(
            "  最近确认 {}  更新 {}  快照接收 {}  阈值 {} 分钟",
            show(&e["lastConfirmed"]),
            show(&e["lastUpdate"]),
            show(&e["snapshotReceived"]),
            e["thresholdMinutes"]
        );
    }
    for t in v["tables"].as_array().unwrap() {
        let bad = t["rows"].as_i64().unwrap_or_default() == 0;
        let hint = if bad {
            t["from"].as_str().unwrap_or("")
        } else {
            ""
        };
        println!(
            "{} {}  {}  {}",
            if bad { "!" } else { " " },
            show(&t["label"]),
            show(&t["rows"]),
            hint
        );
    }
    let b = &v["budget"];
    println!(
        "Space-Track UTC  本小时 {}/{}  今日 {}/{}  {}",
        b["hourCount"],
        b["hourly"],
        b["dayCount"],
        b["daily"],
        if b["exhausted"] == true {
            "额度用尽"
        } else if b["recorded"] == false {
            "无本地计数记录"
        } else {
            ""
        }
    );
}
