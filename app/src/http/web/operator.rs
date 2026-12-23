//! Operator SSR is reached only after verification of a client certificate.
//! The anonymous preview never dispatches to this module.
mod analysis;
pub(super) mod browse;
pub(super) mod comparison;
mod fleet;
mod identities;
mod objects;
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{OptionalExtension, params};
use std::fmt::Write;

const SIZE: u32 = 20;
const VISIBLE: &str = "(operator1_id=?1 OR (operator2_id=?1 AND is_hypothetical=0))";

fn missing() -> Failure {
    Failure::missing("record not found".into())
}
fn encode(id: &str) -> String {
    utf8_percent_encode(id, NON_ALPHANUMERIC).to_string()
}
fn quantity(value: Option<f64>, unit: &str) -> String {
    value
        .filter(|x| x.is_finite())
        .map_or_else(|| "—".into(), |v| format!("{v} {unit}"))
}
fn ratio(job: &screening::Jobs) -> String {
    if job.total == 0 {
        "—".to_owned()
    } else {
        format!("{} / {}", job.completed, job.total)
    }
}
fn field(label: &str, value: &str) -> String {
    format!(r#"<span>{label}<bdi>{value}</bdi></span>"#)
}
fn title(label: &str, id: &str) -> String {
    format!(
        r#"<div class="sky-item-title"><strong>{label}</strong><small dir="ltr">{}</small></div>"#,
        esc(id)
    )
}
fn pair(a: &str, b: &str) -> String {
    format!("<bdi>{}</bdi> · <bdi>{}</bdi>", esc(a), esc(b))
}

struct Message {
    id: String,
    event: Option<String>,
    created: String,
    active: bool,
    hypothetical: bool,
    a: String,
    b: String,
    pc: Option<f64>,
    gps: String,
    distance: Option<f64>,
    speed: Option<f64>,
    first: String,
    second: String,
    source_a: String,
    source_b: String,
}
impl Message {
    const FIELDS:&'static str="id,event_id,created_at,is_active,is_hypothetical,
    object1_name,object2_name,probability_of_collision,tca_gps_nanos,miss_distance_km,relative_speed_km_s,
    trajectory1_id,trajectory2_id,trajectory1_source,trajectory2_source";
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            event: r.get(1)?,
            created: r.get(2)?,
            active: r.get(3)?,
            hypothetical: r.get(4)?,
            a: r.get(5)?,
            b: r.get(6)?,
            pc: r.get(7)?,
            gps: r.get(8)?,
            distance: r.get(9)?,
            speed: r.get(10)?,
            first: r.get(11)?,
            second: r.get(12)?,
            source_a: r.get(13)?,
            source_b: r.get(14)?,
        })
    }
}
enum Scope<'a> {
    Event(&'a str),
    Trajectory(&'a str),
}

impl Page<'_> {
    pub(super) fn workspace(&self, db: &Connection, owner: &str) -> Api<String> {
        if self.path == "/globe" {
            return self.render_globe(db, true);
        }
        if self.path == "/models" {
            return self.gallery(db, true);
        }
        if self.path == "/browse" && self.evidence {
            return self.catalogue_search(db);
        }
        if matches!(self.path, "/statistics" | "/browse") {
            return self.population_page(db, catalogue::authorized_wide()?.as_ref(), true);
        }
        if let Some(id) = sources::id(self.path) {
            if self.evidence {
                return self.evidence_page(db, id);
            }
            return match catalogue::authorized(db, id) {
                Ok(d) => self.sources(db, d, true),
                Err(e) if e.0 == 404 => self.evidence_page(db, id),
                Err(e) => Err(e),
            };
        }
        if self.path == "/launches" {
            return self.launch_feeds(db);
        }
        if self.path == "/environment" {
            return self.environment(db);
        }
        if self.path == "/reentry" {
            return self.reentry(db, true);
        }
        let (heading, body) = match self.path {
            "/objects" => (self.t("obj.title"), self.browse(db, owner)?),
            "/operators" => (self.t("fleet.title"), self.operators(db)?),
            "/" | "/screening" | "/trajectories" => (self.t("sky.local"), self.browse(db, owner)?),
            "/conjunctions" => (self.t("ops.events"), self.browse(db, owner)?),
            "/published" => (self.t("risk.public"), self.browse(db, owner)?),
            "/cdms" => ("CDM".into(), self.browse(db, owner)?),
            path => {
                let (kind, raw) = path
                    .strip_prefix('/')
                    .ok_or_else(missing)?
                    .split_once('/')
                    .ok_or_else(missing)?;
                let id = routes::decode_id(raw)?;
                match kind {
                    "objects" => (self.t("obj.title"), self.object_detail(db, owner, &id)?),
                    "operators" => (self.t("fleet.title"), self.fleet(db, owner, &id)?),
                    "trajectories" => (self.t("sky.local"), self.progress(db, owner, &id)?),
                    "conjunctions" => (self.t("ops.events"), self.event(db, owner, &id)?),
                    "published" => (self.t("risk.public"), self.published_detail(db, &id)?),
                    "cdms" => ("CDM".into(), self.message(db, owner, &id)?),
                    _ => return Err(missing()),
                }
            }
        };
        let nav = if matches!(
            self.path.split('/').nth(1),
            Some("published" | "conjunctions" | "cdms")
        ) {
            format!(
                r#"<nav class="sky-switch"><a href="/conjunctions">{}</a><a href="/cdms">CDM</a><a href="/published">{}</a></nav>{}"#,
                self.t("ops.events"),
                self.t("risk.public"),
                self.legend()
            )
        } else {
            String::new()
        };
        Ok(format!(
            r#"<section class="sky-wrap"><div class="sky-toolbar"><h1>{heading}</h1><small><bdi>{}</bdi></small></div>{nav}{body}</section>"#,
            esc(owner)
        ))
    }
    fn finish(&self, mut out: String, count: u32) -> String {
        if count == 0 {
            out += &self.t("ops.empty")
        }
        out += "</div><nav class=\"sky-pages\">";
        for (show, n, key) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (count > SIZE, self.page + 1, "catalogue.next"),
        ] {
            if show {
                write!(
                    out,
                    r#"<a href="?page={n}{}">{}</a>"#,
                    self.suffix(),
                    self.t(key)
                )
                .unwrap()
            }
        }
        out + "</nav>"
    }
    fn type_name(&self, kind: &str) -> String {
        match kind {
            "hypothetical" | "definitive" | "candidate" => self.t(&format!("ops.{kind}")),
            _ => esc(kind),
        }
    }
    fn upload_card(
        &self,
        db: &Connection,
        owner: &str,
        r: &rusqlite::Row<'_>,
        out: &mut String,
    ) -> Api<()> {
        let id = r.get::<_, String>(0)?;
        let state = screening::snapshot(db, &id, owner)?;
        let kind = r.get::<_, String>(2)?;
        let time = |i: usize| -> rusqlite::Result<String> {
            Ok(r.get::<_, Option<String>>(i)?
                .map(|s| esc(&s))
                .unwrap_or_else(|| "—".into()))
        };
        write!(out,r#"<a class="sky-item" href="/trajectories/{}">{}<small>{} · {} · {}</small><div class="sky-metrics">{}{}</div></a>"#,
                encode(&id),title(&esc(&r.get::<_,String>(1)?),&id),
                self.type_name(&kind),esc(&r.get::<_,String>(3)?.to_ascii_uppercase()),time(4)?,
                field(&self.t("sky.coverage"),&format!("{} → {}",time(5)?,time(6)?)),
                field(&self.t(&format!("ops.{}",state.state)),&ratio(&state.jobs))).unwrap();
        Ok(())
    }
    fn progress(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let p = screening::snapshot(db, id, owner)?;
        let job = &p.jobs;
        let mut out = format!(
            r#"<article class="sky-item">{}<div class="sky-metrics">"#,
            title(&self.t(&format!("ops.{}", p.state)), id)
        );
        for (key, n) in [
            ("ops.queued", job.queued),
            ("ops.processing", job.processing),
            ("ops.failed", job.failed),
        ] {
            out += &field(&self.t(key), &n.to_string())
        }
        out += &field(&self.t("ops.completed"), &ratio(job));
        if let Some(m) = p.cdms {
            out += &field("CDM", &m.total.to_string());
            out += &field(
                &format!("{} —", self.t("ops.pc")),
                &m.unknown_pc.to_string(),
            );
        }
        let (source,kind,fmt,start,end,points):(String,String,String,Option<String>,Option<String>,i64)=db.query_row(
            "SELECT state_source,upload_type,file_format,start_at,end_at,point_count FROM trajectories WHERE id=? AND operator_id=?",
            [id,owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
        out += &field(
            &self.t("sky.coverage"),
            &format!(
                "{} → {}",
                esc(start.as_deref().unwrap_or("—")),
                esc(end.as_deref().unwrap_or("—"))
            ),
        );
        out += &field(
            &esc(&source),
            &format!(
                "{} · {} · N = {points}",
                self.type_name(&kind),
                esc(&fmt.to_ascii_uppercase())
            ),
        );
        let base = format!("/api/v1/trajectory/{}", encode(id));
        write!(out,r#"</div><nav class="sky-switch"><a href="{base}/screening">JSON</a><a href="{base}/metadata">API · metadata</a>"#).unwrap();
        if source != "spacex_optical"
            && db.table_exists(None, "trajectory_files")?
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trajectory_files WHERE trajectory_id=?)",
                [id],
                |r| r.get::<_, bool>(0),
            )?
        {
            write!(
                out,
                r#"<a href="{base}?reference_frame=original">{} ↓</a>"#,
                esc(&fmt)
            )
            .unwrap()
        }
        out += "</nav></article>";
        if source != "spacex_optical"
            && matches!(
                fmt.as_str(),
                "itc" | "oem" | "ocm" | "utc" | "nasa" | "jspoc"
            )
        {
            if let (Some(start), Some(end)) = (start.as_deref(), end.as_deref())
                && let Ok(samples) = crate::feeds::owned_samples(db, id, owner)
            {
                out += &self.trend(&samples, start, end);
            } else {
                write!(
                    out,
                    "<p>{} · {}</p>",
                    self.t("sky.elements"),
                    self.t("sky.unavailable")
                )
                .unwrap()
            }
        }
        if p.state == "completed" {
            out += "<h2>CDM</h2>";
            out += &self.messages(db, owner, Scope::Trajectory(id))?;
        }
        Ok(out)
    }
    fn event_card(&self, r: &rusqlite::Row<'_>, out: &mut String) -> Api<()> {
        let id = r.get::<_, String>(0)?;
        write!(
            out,
            r#"<a class="sky-item" href="/conjunctions/{}">{}<small>{} · {}</small></a>"#,
            encode(&id),
            title(&pair(&r.get::<_, String>(1)?, &r.get::<_, String>(2)?), &id),
            self.t("ops.updated"),
            esc(&r.get::<_, String>(3)?)
        )
        .unwrap();
        Ok(())
    }
    fn event(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let (a,b,updated):(String,String,String)=db.query_row("SELECT object1_name,object2_name,updated_time FROM events WHERE id=? AND (operator1_id=? OR operator2_id=?)",
        [id,owner,owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or_else(missing)?;
        Ok(format!(
            r#"<article class="sky-item">{}<small>{} · {}</small></article>{}<h2>CDM</h2>{}"#,
            title(&pair(&a, &b), id),
            self.t("ops.updated"),
            esc(&updated),
            self.operator_trend(db, owner, id)?,
            self.messages(db, owner, Scope::Event(id))?
        ))
    }
    fn messages(&self, db: &Connection, owner: &str, scope: Scope<'_>) -> Api<String> {
        let (filter, id) = match scope {
            Scope::Event(id) => ("event_id=?2 AND is_hypothetical=0", Some(id)),
            Scope::Trajectory(id) => (
                "trajectory1_id=?2 AND operator1_id=?1 AND is_hypothetical=(SELECT upload_type='hypothetical' FROM trajectories WHERE id=?2 AND operator_id=?1)",
                Some(id),
            ),
        };
        let mut stmt=db.prepare(&format!("SELECT {} FROM cdms WHERE {VISIBLE} AND {filter} ORDER BY seq DESC,id LIMIT ?3 OFFSET ?4",Message::FIELDS))?;
        let mut rows = stmt.query(params![owner, id, SIZE + 1, (self.page - 1) * SIZE])?;
        let mut out = String::from(r#"<div class="sky-cards">"#);
        let mut count = 0;
        while let Some(r) = rows.next()? {
            count += 1;
            if count > SIZE {
                break;
            }
            self.message_card(r, &mut out)?;
        }
        Ok(self.finish(out, count))
    }
    fn message_card(&self, r: &rusqlite::Row<'_>, out: &mut String) -> Api<()> {
        let m = Message::read(r)?;
        write!(
            out,
            r#"<a class="sky-item" href="/cdms/{}">{}</a>"#,
            encode(&m.id),
            self.card(&m)
        )
        .unwrap();
        Ok(())
    }
    fn card(&self, m: &Message) -> String {
        let status = self.t(if m.active {
            "ops.active"
        } else {
            "ops.history"
        });
        let mut out = title(&pair(&m.a, &m.b), &m.id);
        write!(
            out,
            "<small>{} · {status} · {}</small><div class=\"sky-metrics\">",
            if m.hypothetical {
                self.t("ops.hypothetical")
            } else {
                "CDM".into()
            },
            esc(&m.created)
        )
        .unwrap();
        let pc =
            m.pc.filter(|x| (0.0..=1.0).contains(x))
                .map(|x| {
                    if x == 0. {
                        "0".to_owned()
                    } else {
                        format!("{x:.5e}")
                    }
                })
                .unwrap_or_else(|| "—".into());
        out += &field(&self.t("ops.pc"), &format!("{pc} · {}", self.band(m.pc)));
        out += &field(&self.t("sky.distance"), &quantity(m.distance, "km"));
        out += &field(&self.t("ops.speed"), &quantity(m.speed, "km/s"));
        out += &field("TCA · GPS ns", &esc(&m.gps));
        out + "</div>"
    }
    fn message(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let m = db
            .query_row(
                &format!(
                    "SELECT {} FROM cdms WHERE {VISIBLE} AND id=?2",
                    Message::FIELDS
                ),
                [owner, id],
                Message::read,
            )
            .optional()?
            .ok_or_else(missing)?;
        let mut out = format!(
            r#"<article class="sky-item">{}<div class="sky-metrics">"#,
            self.card(&m)
        );
        // Keep the source UTC label separate from the exact GPS nanoseconds.
        let label:Option<String>=db.query_row(&format!(
            "SELECT CASE WHEN length(CAST(file_json AS BLOB))<=262144 THEN
             CASE WHEN json_valid(file_json) THEN CAST(json_extract(file_json,'$.TCA') AS TEXT) END END
             FROM cdms WHERE {VISIBLE} AND id=?2"),[owner,id],|r|r.get(0))?;
        if let Some((utc, _)) = label
            .filter(|s| s.len() <= 40 && s.ends_with('Z'))
            .and_then(|s| crate::utc::timestamp(&s).ok())
        {
            out += &field("TCA · UTC", &esc(&utc));
        }
        for (name, source, track) in [
            (&m.a, &m.source_a, &m.first),
            (&m.b, &m.source_b, &m.second),
        ] {
            out += &field(&esc(name), &format!("{} · {}", esc(source), esc(track)))
        }
        let url = format!("/api/v1/cdm/{}", encode(id));
        write!(out,r#"</div><nav class="sky-switch"><a href="{url}">JSON</a><a href="{url}?format=kvn">KVN</a>"#).unwrap();
        if !m.hypothetical&&let Some(event)=m.event&&db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE id=? AND (operator1_id=? OR operator2_id=?))",[event.as_str(),owner,owner],|r|r.get::<_,bool>(0))?{
            write!(out,r#"<a href="/conjunctions/{}">{}</a>"#,encode(&event),self.t("ops.events")).unwrap()
        }
        Ok(out + "</nav></article>")
    }
}
