//! GP data and bounded SGP4 predictions. Never manufacture TLE lines from CSV.
use super::*;
use rusqlite::OptionalExtension;
use spacesafety_gp::{Classification, Elements, Frame, Orbit, chrono};
mod track;

struct Record {
    elements: Elements,
    lines: Option<[String; 2]>,
}
pub(super) struct Lookup {
    id: u64,
    local: Option<Record>,
    text: bool,
    span: f64,
    step_ms: i64,
    count: usize,
}
fn unavailable(msg: &str) -> Failure {
    Failure(503, "service_unavailable", msg.into(), json!({}))
}
fn missing(id: u64) -> Failure {
    Failure::missing(format!("no GP elements for NORAD {id}"))
}
fn snapshot(db: &Connection, id: u64) -> Api<Record> {
    if !db.table_exists(None, "ct_gp")? {
        return Err(unavailable("CelesTrak snapshot unavailable"));
    }
    let mut stmt = db.prepare(
        &"SELECT name,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,
    ephemeris,classification,element,revolution,bstar,dot,ddot FROM ct_gp WHERE norad=?1"
            .replace("ct_gp", crate::debris::relation(db)?),
    )?;
    let mut rows = stmt.query([id as i64])?;
    let r = rows.next()?.ok_or_else(|| missing(id))?;
    let utc = crate::utc::timestamp(&r.get::<_, String>(2)?)
        .map_err(|_| Failure::internal())?
        .0;
    Ok(Record {
        elements: Elements {
            norad_id: id,
            object_name: r.get(0)?,
            international_designator: r.get(1)?,
            datetime: utc
                .parse::<chrono::DateTime<chrono::Utc>>()
                .map_err(|_| Failure::internal())?
                .naive_utc(),
            mean_motion: r.get(3)?,
            eccentricity: r.get(4)?,
            inclination: r.get(5)?,
            right_ascension: r.get(6)?,
            argument_of_perigee: r.get(7)?,
            mean_anomaly: r.get(8)?,
            ephemeris_type: r.get(9)?,
            classification: match r.get::<_, String>(10)?.as_str() {
                "U" => Classification::Unclassified,
                "C" => Classification::Classified,
                "S" => Classification::Secret,
                _ => return Err(Failure::internal()),
            },
            element_set_number: r.get::<_, u32>(11)?.into(),
            revolution_number: r.get::<_, u32>(12)?.into(),
            drag_term: r.get(13)?,
            mean_motion_dot: r.get(14)?,
            mean_motion_ddot: r.get(15)?,
        },
        lines: None,
    })
}
fn cached_track(db: &Connection, id: u64) -> Api<Option<Record>> {
    if !db.table_exists(None, "space_track_gp")? {
        return Ok(None);
    }
    let data = db
        .query_row(
            "SELECT name,line1,line2 FROM space_track_gp WHERE norad_id=? AND line1<>'' AND line2<>''",
            [id as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    data.map(|(name, a, b)| {
        track::parse(id, &format!("0 {name}\n{a}\n{b}")).map_err(|_| Failure::internal())
    })
    .transpose()
}
impl Lookup {
    pub(super) fn parse(db: &Connection, uri: &hyper::Uri) -> Api<Self> {
        let q = lists::Query::parse(uri.query().unwrap_or_default())?.0;
        let get = |k: &str| q.get(k).map(String::as_str);
        let mut norad = get("norad_id")
            .map(str::parse::<u64>)
            .transpose()
            .map_err(|_| lists::bad("norad_id"))?;
        if let Some(obj) = get("object_id") {
            let n = db
                .query_row("SELECT norad_id FROM objects WHERE id=?1", [obj], |r| {
                    r.get::<_, Option<u32>>(0).map(|n| n.map(u64::from))
                })
                .optional()?
                .ok_or_else(|| Failure::missing("object not found".into()))?
                .ok_or_else(|| Failure::bad("object has no norad_id"))?;
            if norad.is_some_and(|id| id != n) {
                return Err(Failure::bad("object and norad_id disagree"));
            }
            norad = Some(n);
        }
        let id = norad
            .filter(|n| (1..=999999999).contains(n))
            .ok_or_else(|| lists::bad("norad_id"))?;
        let number = |k: &str, default: f64, min: f64, max: f64| -> Api<f64> {
            let n = get(k)
                .map(str::parse::<f64>)
                .transpose()
                .map_err(|_| lists::bad(k))?
                .unwrap_or(default);
            if !(min..=max).contains(&n) {
                return Err(lists::bad(k));
            }
            Ok(n)
        };
        let span = number("propagate", 0., 0., 168.)?;
        let step = number("step_seconds", 60., 1., 3600.)?;
        let step_ms = (step * 1000.).round() as i64;
        if (step * 1000. - step_ms as f64).abs() > 1e-6 {
            return Err(lists::bad("step_seconds"));
        }
        let text = match get("format")
            .unwrap_or("json")
            .to_ascii_lowercase()
            .as_str()
        {
            "3le" | "text" => true,
            "json" => false,
            _ => return Err(lists::bad("format")),
        };
        let count = if span == 0. || text {
            0
        } else {
            (span * 3600000. / step_ms as f64).floor() as usize + 1
        };
        if count > 10081 {
            return Err(Failure::bad(
                "increase step_seconds to stay within 10081 states",
            ));
        }
        let local = match get("source") {
            Some("celestrak") if text => {
                return Err(Failure::bad("CelesTrak GP snapshot has no raw TLE"));
            }
            Some("celestrak") => Some(snapshot(db, id)?),
            Some("space-track") => cached_track(db, id)?,
            None if text => cached_track(db, id)?,
            None => {
                let st = cached_track(db, id)?;
                match snapshot(db, id) {
                    Ok(ct) => Some(match st {
                        Some(other) if other.elements.datetime >= ct.elements.datetime => other,
                        _ => ct,
                    }),
                    Err(Failure(404 | 503, ..)) if st.is_some() || track::configured() => st,
                    Err(e) => return Err(e),
                }
            }
            _ => return Err(lists::bad("source")),
        };
        Ok(Self {
            id,
            local,
            text,
            span,
            step_ms,
            count,
        })
    }
    pub(super) fn run(self) -> Api<Reply> {
        let record = match self.local {
            Some(v) => v,
            None => track::get(self.id)?,
        };
        let e = &record.elements;
        let name = e.object_name.as_deref().unwrap_or_default();
        if self.text {
            let [a, b] = record.lines.as_ref().ok_or_else(Failure::internal)?;
            let title = if name.is_empty() {
                String::new()
            } else {
                format!("0 {name}\n")
            };
            return Response::builder()
                .header("content-type", "text/plain; charset=utf-8")
                .body(Full::new(Bytes::from(format!("{title}{a}\n{b}\n"))))
                .map_err(|_| Failure::internal());
        }
        let orbit = Orbit::new(e).map_err(|_| unavailable("unsupported GP elements"))?;
        let period = 1440. / e.mean_motion;
        let axis = (398600.4418 / (std::f64::consts::TAU / (period * 60.)).powi(2)).cbrt();
        let now = store::now_ms().map_err(|_| Failure::internal())?;
        let age = (now - e.datetime.and_utc().timestamp_millis()) as f64 / 3600000.;
        let class = match e.classification {
            Classification::Unclassified => "U",
            Classification::Classified => "C",
            Classification::Secret => "S",
        };
        let data = json!({
            "gp":spacesafety_gp::MeanElements::from(e),
            "norad_id":self.id,"object_name":name,"source":if record.lines.is_some(){"space-track"}else{"celestrak"},
            "epoch":iso(e.datetime),"age_hours":round(age,100.),"classification":class,
            "international_designator":e.international_designator.as_deref().unwrap_or_default(),
            "inclination_deg":e.inclination,"raan_deg":e.right_ascension,"eccentricity":e.eccentricity,
            "arg_perigee_deg":e.argument_of_perigee,"mean_anomaly_deg":e.mean_anomaly,
            "mean_motion_rev_per_day":e.mean_motion,"bstar":e.drag_term,"rev_number":e.revolution_number,
            "element_set_number":e.element_set_number,"period_min":round(period,1e4),
            "altitude_km":round(axis-6378.137,1e3),"apogee_km":round(axis*(1.+e.eccentricity)-6378.137,1e3),
            "perigee_km":round(axis*(1.-e.eccentricity)-6378.137,1e3),
            "tle":record.lines.as_ref().map(|[a,b]|json!({"line1":a,"line2":b}))
        });
        if self.count == 0 {
            return Ok(json_reply(200, data));
        }
        let states: Vec<_> = (0..self.count)
            .filter_map(|i| {
                let p = orbit.at(i as i64 * self.step_ms, Frame::Eme2000).ok()?;
                Some(Point {
                    epoch: iso(p.utc),
                    position: p.position_km.map(|x| round(x, 1e6)),
                    velocity: p.velocity_km_s.map(|x| round(x, 1e9)),
                })
            })
            .collect();
        let response = Prediction {
            data,
            propagation: Propagation {
                model: "SGP4",
                frame: "EME2000",
                has_covariance: false,
                failures: self.count - states.len(),
                span_hours: self.span,
                step_seconds: self.step_ms as f64 / 1000.,
                states,
            },
        };
        lists::response(serde_json::to_vec(&response).map_err(|_| Failure::internal())?)
    }
}
fn iso(dt: chrono::NaiveDateTime) -> String {
    dt.and_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn round(x: f64, n: f64) -> f64 {
    (x * n).round() / n
}
#[derive(serde::Serialize)]
struct Prediction {
    #[serde(flatten)]
    data: Value,
    propagation: Propagation,
}
#[derive(serde::Serialize)]
struct Propagation {
    model: &'static str,
    frame: &'static str,
    has_covariance: bool,
    failures: usize,
    span_hours: f64,
    step_seconds: f64,
    states: Vec<Point>,
}
#[derive(serde::Serialize)]
struct Point {
    epoch: String,
    position: [f64; 3],
    velocity: [f64; 3],
}
#[test]
#[ignore = "requires a real CelesTrak GP snapshot"]
fn observed_gp() {
    let db = database(false).unwrap();
    let id: i64 = db
        .query_row(
            "SELECT norad FROM ct_gp WHERE motion BETWEEN 13 AND 16 ORDER BY epoch DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let uri = format!("/api/v1/tle?norad_id={id}&source=celestrak&propagate=168")
        .parse()
        .unwrap();
    let query = Lookup::parse(&db, &uri).unwrap();
    assert_eq!(query.count, 10081);
    let reply = query.run().unwrap();
    let bytes = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(reply.into_body().collect())
        .unwrap()
        .to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let p = &v["propagation"];
    eprintln!(
        "NORAD {id}, epoch {}, {} bytes, {} failures",
        v["epoch"],
        bytes.len(),
        p["failures"]
    );
    assert_eq!(v["norad_id"], id);
    assert_eq!(
        p["states"].as_array().unwrap().len() + p["failures"].as_u64().unwrap() as usize,
        10081
    );
    assert!(p["states"][0]["position"][0].is_number());
    if let Some(exe) = std::env::var_os("SS_TEST_MCP") {
        compare_mcp(exe, &v);
    }
}
#[cfg(test)]
fn compare_mcp(exe: std::ffi::OsString, v: &Value) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"propagate_gp","arguments":{"elements":v["gp"],"count":61}}}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let reply: Value =
        serde_json::from_slice(output.stdout.split(|&b| b == b'\n').nth(1).unwrap()).unwrap();
    let result = &reply["result"]["structuredContent"];
    assert_eq!(result["norad_id"], v["norad_id"]);
    assert_eq!(result["frame"], "EME2000");
    let states = result["states"].as_array().unwrap();
    assert_eq!(states.len(), 61);
    for (i, s) in states.iter().enumerate() {
        let expected = &v["propagation"]["states"][i];
        assert_eq!(
            s["epoch_ms"],
            crate::utc::timestamp(expected["epoch"].as_str().unwrap())
                .unwrap()
                .1
        );
        for k in 0..3 {
            assert_eq!(
                round(s["position_km"][k].as_f64().unwrap(), 1e6),
                expected["position"][k].as_f64().unwrap()
            );
            assert_eq!(
                round(s["velocity_km_s"][k].as_f64().unwrap(), 1e9),
                expected["velocity"][k].as_f64().unwrap()
            );
        }
    }
    eprintln!("61 GP samples agree at HTTP precision");
}
