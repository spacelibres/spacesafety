use super::*;
// Only these compile-time identifiers may enter SQL. Filters never become SQL.
struct Domain {
    id: &'static str,
    table: &'static str,
    label: &'static str,
    keys: &'static str,
    time: Option<&'static str>,
    join: Option<&'static str>,
    consumer: &'static str,
}
const DOMAINS: &[Domain] = &[
    Domain {
        id: "cdm-public",
        table: "space_track_cdm_public",
        label: "公开发布的 CDM",
        keys: "cdm_id",
        time: Some("tca"),
        join: Some("sat1_norad"),
        consumer: "app/conjunctions（页面）· api/v1/cdm?source=public",
    },
    Domain {
        id: "tip",
        table: "space_track_tip",
        label: "再入预测（TIP）",
        keys: "norad_id,msg_epoch,decay_epoch",
        time: Some("decay_epoch"),
        join: Some("norad_id"),
        consumer: "app/reentry（页面）",
    },
    Domain {
        id: "decay",
        table: "space_track_decay",
        label: "Space-Track 再入消息",
        keys: "norad_id,msg_epoch",
        time: Some("decay_epoch"),
        join: Some("norad_id"),
        consumer: "app/reentry（页面）",
    },
    Domain {
        id: "space-weather",
        table: "space_weather",
        label: "空间天气（逐日）",
        keys: "day",
        time: Some("day"),
        join: None,
        consumer: "app/environment（页面）",
    },
    Domain {
        id: "eop",
        table: "earth_orientation",
        label: "地球定向参数（逐日）",
        keys: "mjd",
        time: Some("mjd"),
        join: None,
        consumer: "app/environment（页面）",
    },
    Domain {
        id: "fragmentation",
        table: "discos_fragmentation",
        label: "解体事件",
        keys: "discos_id",
        time: Some("epoch"),
        join: None,
        consumer: "app/launches（页面）",
    },
    Domain {
        id: "boxscore",
        table: "space_track_boxscore",
        label: "各国家/组织在轨与再入数量",
        keys: "country",
        time: None,
        join: None,
        consumer: "app/launches（页面）",
    },
    Domain {
        id: "keeptrack-conjunction",
        table: "keeptrack_conjunction",
        label: "KeepTrack 交会告警",
        keys: "id",
        time: Some("tca"),
        join: None,
        consumer: "KeepTrack 摘要核对（全量筛查读取 socrates_event）",
    },
    Domain {
        id: "keeptrack-launch-stat",
        table: "keeptrack_launch_stat",
        label: "KeepTrack 发射统计",
        keys: "kind,key1,key2",
        time: Some("fetched_at"),
        join: None,
        consumer: "app/launches（页面）",
    },
    Domain {
        id: "keeptrack-reentry",
        table: "keeptrack_reentry",
        label: "KeepTrack 再入预测",
        keys: "norad_id",
        time: Some("decay_epoch"),
        join: Some("norad_id"),
        consumer: "app/reentry（页面）",
    },
    Domain {
        id: "keeptrack-upcoming-launch",
        table: "keeptrack_upcoming_launch",
        label: "KeepTrack 待发射",
        keys: "id",
        time: Some("net"),
        join: None,
        consumer: "app/launches（页面）",
    },
];
const AUX: &[(&str, &str)] = &[
    ("launch_site", "Space-Track 发射场代码"),
    ("trajectories", "星历索引，可能含公开 ITC 与运营方上传"),
    (
        "trajectory_files",
        "星历正文表，仅统计行数，分库时可能不在本库",
    ),
    ("cdms", "自主筛查产物，与公开 CDM 分开统计"),
    ("events", "自主筛查事件聚合"),
    ("object_sources", "逐源元素集对照"),
    ("master_element_set", "轨道元素集选择结果"),
    ("catalog", "运营方星历索引"),
    ("credentials", "部署也可通过环境变量配置凭据"),
    ("screening_jobs", "筛查队列"),
    ("pagination_tokens", "分页游标"),
];

fn coverage(db: &Connection, table: &str, key: &str) -> Result<Option<(i64, i64, &'static str)>> {
    let (catalogue, column) = if db.table_exists(None, "object_classification")? {
        ("object_classification", "norad_id")
    } else if db.table_exists(None, "ct_satcat")? {
        ("ct_satcat", "norad")
    } else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT count(CASE WHEN EXISTS(SELECT 1 FROM {catalogue} c WHERE c.{column}=s.id) THEN 1 END),count(*) FROM (SELECT DISTINCT {key} AS id FROM {table} WHERE {key} IS NOT NULL) s"
    );
    Ok(Some(db.query_row(&sql, [], |r| {
        Ok((r.get(0)?, r.get(1)?, catalogue))
    })?))
}

fn inspect(db: &Connection, now: i64, d: &Domain, findings: &mut Vec<Value>) -> Result<Value> {
    let mut add = |level: &str, message: String| {
        findings.push(json!({"domain":d.id,"level":level,"message":message}))
    };
    let table = d.table;
    let mut row = json!({"id":d.id,"table":table,"label":d.label,"rows":null,"keys":null,"duplicateKeys":null,
      "timeColumn":d.time,"timeFirst":null,"timeLast":null,"nullTimes":null,"gaps":null,"joinCoverage":null,
      "consumer":d.consumer,"freshnessDays":null,"lastObserved":null,"source":null});
    let Some(n) = count(db, table)? else {
        add("fail", format!("{table} 缺表"));
        return Ok(row);
    };
    let keys: i64 = db.query_row(
        &format!(
            "SELECT count(*) FROM (SELECT 1 FROM {table} GROUP BY {})",
            d.keys
        ),
        [],
        |r| r.get(0),
    )?;
    row["rows"] = json!(n);
    row["keys"] = json!(keys);
    row["duplicateKeys"] = json!(n - keys);
    row["nullTimes"] = json!(0);
    if n == 0 {
        add("fail", format!("{table} 为空"))
    }
    if keys < n {
        add("fail", format!("主键 {} 重复 {} 行", d.keys, n - keys))
    }
    if let Some(t) = d.time {
        let date = match t {
            "mjd" => {
                "CASE WHEN typeof(mjd) IN ('integer','real') AND cast(mjd AS INTEGER)=mjd THEN date(mjd+2400000.5) END"
            }
            "day" => "CASE WHEN date(day,'+0 days')=day THEN day END",
            _ => t,
        };
        let gap_expr = if matches!(t, "day" | "mjd") {
            "cast(julianday(max(stamp))-julianday(min(stamp))+1 AS INTEGER)-count(DISTINCT stamp)"
        } else {
            "NULL"
        };
        let sql=format!("SELECT cast(min(stamp) AS TEXT),cast(max(stamp) AS TEXT),count(*)-count(stamp),{gap_expr},
            (?1/1000.0-unixepoch(max(stamp)))/86400.0 FROM (SELECT nullif({date},'') AS stamp FROM {table})");
        let (first, last, nulls, gaps, age) = db.query_row(&sql, [now], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<f64>>(4)?,
            ))
        })?;
        row["timeFirst"] = json!(first);
        row["timeLast"] = json!(last);
        row["nullTimes"] = json!(nulls);
        row["freshnessDays"] = json!(age.map(|v| v.floor() as i64));
        if nulls > 0 {
            add("fail", format!("{t} 有 {nulls} 行时间为空或无效"))
        }
        if matches!(t, "mjd" | "day") {
            row["gaps"] = json!(gaps);
            if let Some(g) = gaps.filter(|g| *g > 0) {
                let mut q = db.prepare(&format!(
                    "WITH days AS (SELECT DISTINCT {date} AS stamp FROM {table}),
                    edges AS (SELECT stamp,lag(stamp) OVER(ORDER BY stamp) AS prev FROM days)
                    SELECT date(prev,'+1 day'),date(stamp,'-1 day') FROM edges
                    WHERE julianday(stamp)-julianday(prev)>1 ORDER BY stamp LIMIT 16"
                ))?;
                let ranges = q
                    .query_map([], |r| Ok([r.get::<_, String>(0)?, r.get::<_, String>(1)?]))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                row["firstGapRanges"] = json!(ranges);
                let note = if t == "day" {
                    "。CelesTrak 导入仅保留 OBS 观测，插值日也会形成缺口"
                } else {
                    ""
                };
                add("fail", format!("逐日序列缺 {g} 天{note}"))
            }
            if db.table_exists(None, "environment_snapshot")? {
                let feed = if t == "mjd" {
                    store::Feed::Orientation
                } else {
                    store::Feed::Weather
                };
                let last: Option<String> = db
                    .query_row(
                        "SELECT last_observed FROM environment_snapshot WHERE source=?",
                        [feed.label()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(day) = last {
                    row["source"] = json!(feed.label());
                    row["lastObserved"] = json!(day);
                }
            }
        }
        if let Some(days) = age.filter(|a| a.floor() > 30.) {
            add(
                "note",
                format!("表内最新记录距今 {} 天，历史数据可能正常", days.floor()),
            )
        }
    }
    if let Some(key) = d.join {
        if let Some((resolved, total, source)) = coverage(db, table, key)? {
            row["joinCoverage"] = json!(format!("{resolved}/{total}"));
            row["joinSource"] = json!(source);
            if resolved < total {
                add(
                    "warn",
                    format!("{} / {total} 个编号无法关联 {source}", total - resolved),
                )
            }
        } else if n > 0 {
            add("warn", "未找到可供关联的编目表".into())
        }
    }
    Ok(row)
}

pub(super) fn report(db: &Connection, now: i64, filter: Option<&str>) -> Result<Value> {
    let mut rows = vec![];
    let mut findings = vec![];
    for d in DOMAINS
        .iter()
        .filter(|d| filter.is_none_or(|v| v == d.id || v == d.table))
    {
        rows.push(inspect(db, now, d, &mut findings)?);
    }
    if rows.is_empty() {
        return Err(format!(
            "unknown domain, choose {}",
            DOMAINS.iter().map(|d| d.id).collect::<Vec<_>>().join(", ")
        )
        .into());
    }
    let mut aux = vec![];
    for &(table, reason) in AUX {
        aux.push(json!({"table":table,"reason":reason,"rows":count(db,table)?}))
    }
    let failed = findings.iter().any(|f| f["level"] == "fail");
    Ok(
        json!({"utc":store::utc(db,now)?,"domains":rows,"findings":findings,"emptyStates":aux,"failed":failed}),
    )
}
pub(super) fn print(report: &Value) {
    println!("{}  数据清单（— 表示不可用）", show(&report["utc"]));
    let mut total = 0;
    for r in report["domains"].as_array().unwrap() {
        total += r["rows"].as_i64().unwrap_or(0);
        println!(
            "{}  {} 行  重复 {}  缺日 {}  关联 {}  最晚时间 {}  最后观测 {}  {}",
            show(&r["label"]),
            show(&r["rows"]),
            show(&r["duplicateKeys"]),
            show(&r["gaps"]),
            show(&r["joinCoverage"]),
            show(&r["timeLast"]),
            show(&r["lastObserved"]),
            show(&r["consumer"])
        );
        if let Some(ranges) = r["firstGapRanges"].as_array() {
            for pair in ranges {
                println!("  缺口  {} 至 {}", show(&pair[0]), show(&pair[1]))
            }
        }
    }
    println!("合计 {total} 行。预计交会、再入或发射日期可能在未来。");
    for entry in report["emptyStates"].as_array().unwrap() {
        println!(
            "  {}  {} 行  {}",
            show(&entry["table"]),
            show(&entry["rows"]),
            show(&entry["reason"])
        )
    }
    for f in report["findings"].as_array().unwrap() {
        println!(
            "{}  {}  {}",
            show(&f["level"]),
            show(&f["domain"]),
            show(&f["message"])
        )
    }
    if report["failed"] == false {
        println!("数据清单检查通过")
    }
}
