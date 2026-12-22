//! The HTML and attachment paths iterate exactly the same scoped projections.
use super::*;
const MAX_ROWS: u32 = 5000;
const TYPES: &[(&str, &str)] = &[
    ("definitive", "ops.definitive"),
    ("hypothetical", "ops.hypothetical"),
    ("candidate", "ops.candidate"),
];
const STATES: &[(&str, &str)] = &[
    ("screened", "ops.screened"),
    ("not_screened", "ops.not_screened"),
    ("superseded", "ops.superseded"),
];
const ACTIVE: &[(&str, &str)] = &[("active", "ops.active"), ("history", "ops.history")];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Tracks,
    Events,
    Messages,
    None,
}
#[derive(Clone, Copy)]
pub(in crate::http::web) struct Filters {
    kind: Kind,
    upload: &'static str,
    status: &'static str,
}
impl Filters {
    pub(in crate::http::web) fn parse(path: &str, args: &Words) -> Api<Self> {
        let kind = match path {
            "/" | "/trajectories" | "/screening" => Kind::Tracks,
            "/conjunctions" => Kind::Events,
            "/cdms" => Kind::Messages,
            _ => Kind::None,
        };
        let choice = |name: &str, allowed: &[(&'static str, &str)]| -> Api<&'static str> {
            let Some(v) = args.get(name).filter(|s| !s.is_empty()) else {
                return Ok("");
            };
            allowed
                .iter()
                .find(|(key, _)| key == v)
                .map(|(key, _)| *key)
                .ok_or_else(|| Failure::bad("invalid workspace filter"))
        };
        let upload = choice(
            "upload_type",
            if kind == Kind::Tracks { TYPES } else { &[] },
        )?;
        let status = choice(
            "status",
            match kind {
                Kind::Tracks => STATES,
                Kind::Messages => ACTIVE,
                _ => &[],
            },
        )?;
        Ok(Self {
            kind,
            upload,
            status,
        })
    }
    pub(in crate::http::web) fn hidden(self) -> String {
        format!(
            r#"<input type="hidden" name="upload_type" value="{}"><input type="hidden" name="status" value="{}">"#,
            self.upload, self.status
        )
    }
    fn sql(self) -> Api<(&'static str, String)> {
        Ok(match self.kind{
            Kind::Tracks=>("trajectories","SELECT t.id,coalesce(o.object_name,t.object_id) AS object_name,t.upload_type,t.file_format,t.uploaded_at,t.start_at,t.end_at,t.screened_status,t.state_source,t.point_count,t.object_id,o.norad_id
               FROM trajectories t LEFT JOIN objects o ON o.id=t.object_id AND o.operator_id=t.operator_id
               WHERE t.operator_id=?1 AND (?2='' OR instr(upper(coalesce(o.object_name,'')),upper(?2))>0 OR t.id=?2 OR t.object_id=?2 OR CAST(o.norad_id AS TEXT)=?2)
               AND (?3='' OR t.upload_type=?3) AND (?4='' OR t.screened_status=?4)
               ORDER BY t.seq DESC,t.id LIMIT ?5 OFFSET ?6".into()),
            Kind::Events=>("events","SELECT id,object1_name,object2_name,updated_time,creation_time,first_cdm_tca_gps_nanos
               FROM events WHERE (operator1_id=?1 OR operator2_id=?1)
               AND (?2='' OR id=?2 OR instr(upper(object1_name),upper(?2))>0 OR instr(upper(object2_name),upper(?2))>0)
               ORDER BY updated_time DESC,id LIMIT ?5 OFFSET ?6".into()),
            Kind::Messages=>("cdms",format!("SELECT {} FROM cdms WHERE {VISIBLE}
                AND (?2='' OR id=?2 OR event_id=?2 OR trajectory1_id=?2 OR trajectory2_id=?2 OR instr(upper(object1_name),upper(?2))>0 OR instr(upper(object2_name),upper(?2))>0)
                AND (?4='' OR is_active=(?4='active')) ORDER BY seq DESC,id LIMIT ?5 OFFSET ?6",Message::FIELDS)),
            Kind::None=>return Err(missing()),
        })
    }
}
fn select(
    page: &Page<'_>,
    name: &str,
    label: &str,
    items: &[(&str, &str)],
    selected: &str,
) -> String {
    let mut out = format!(
        r#"<select class="cs-trigger" name="{name}" aria-label="{label}"><option value="">{label}</option>"#
    );
    for (value, key) in items {
        write!(
            out,
            r#"<option value="{value}" {}>{}</option>"#,
            if *value == selected { "selected" } else { "" },
            page.t(key)
        )
        .unwrap()
    }
    out + "</select>"
}
impl Page<'_> {
    pub(super) fn suffix(&self) -> String {
        let mut s = String::new();
        for (k, v) in [
            ("q", self.q),
            ("upload_type", self.filters.upload),
            ("status", self.filters.status),
        ] {
            if !v.is_empty() {
                write!(s, "&amp;{k}={}", encode(v)).unwrap()
            }
        }
        if self.path.starts_with("/trajectories/") {
            write!(s, "&amp;metric={}", self.metric.key()).unwrap()
        }
        s
    }
    fn controls(&self) -> String {
        let mut out = format!(
            r#"<div class="sky-toolbar"><form class="sky-switch"><input class="cs-trigger" type="search" name="q" aria-label="{0}" placeholder="{0}" value="{1}">"#,
            self.t("nav.searchLabel"),
            esc(self.q)
        );
        if self.filters.kind == Kind::Tracks {
            out += &select(
                self,
                "upload_type",
                &self.t("ops.type"),
                TYPES,
                self.filters.upload,
            )
        }
        if matches!(self.filters.kind, Kind::Tracks | Kind::Messages) {
            out += &select(
                self,
                "status",
                &self.t("ops.status"),
                if self.filters.kind == Kind::Tracks {
                    STATES
                } else {
                    ACTIVE
                },
                self.filters.status,
            )
        }
        write!(out,r#"<button class="cs-trigger">{}</button></form><nav class="sky-switch"><a href="?export=csv{}">CSV ↓</a><a href="?export=json{}">JSON ↓</a></nav></div>"#,self.t("nav.searchLabel"),self.suffix(),self.suffix()).unwrap();
        out
    }
    fn each(
        &self,
        stmt: &mut rusqlite::Statement<'_>,
        owner: &str,
        limit: u32,
        offset: u32,
        mut visit: impl FnMut(&rusqlite::Row<'_>) -> Api<()>,
    ) -> Api<u32> {
        let mut rows = stmt.query(params![
            owner,
            self.q,
            self.filters.upload,
            self.filters.status,
            limit + 1,
            offset
        ])?;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            n += 1;
            if n > limit {
                break;
            }
            visit(row)?;
        }
        Ok(n)
    }
    pub(super) fn browse(&self, db: &Connection, owner: &str) -> Api<String> {
        let (_, sql) = self.filters.sql()?;
        let mut stmt = db.prepare(&sql)?;
        let mut out = self.controls();
        out += r#"<div class="sky-cards">"#;
        let count = self.each(&mut stmt, owner, SIZE, (self.page - 1) * SIZE, |r| {
            match self.filters.kind {
                Kind::Tracks => self.upload_card(db, owner, r, &mut out)?,
                Kind::Events => self.event_card(r, &mut out)?,
                Kind::Messages => self.message_card(r, &mut out)?,
                Kind::None => return Err(missing()),
            }
            Ok(())
        })?;
        Ok(self.finish(out, count))
    }
    pub(in crate::http::web) fn attachment(
        &self,
        db: &Connection,
        owner: &str,
        format: &str,
    ) -> Api<Reply> {
        if !matches!(format, "csv" | "json") {
            return Err(Failure::bad("expected csv or json"));
        }
        let (name, sql) = self.filters.sql()?;
        let mut stmt = db.prepare(&sql)?;
        let names = stmt
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let columns = names
            .iter()
            .map(|key| (key.as_str(), key.as_str()))
            .collect::<Vec<_>>();
        let mut out = export::Download::new(&columns, format == "json");
        let count = self.each(&mut stmt, owner, MAX_ROWS, 0, |r| {
            out.push(lists::project(r)?)
        })?;
        if count > MAX_ROWS {
            return Err(Failure(
                413,
                "payload_too_large",
                "narrow the export filters".into(),
                json!({"max_rows":MAX_ROWS}),
            ));
        }
        let now = store::now_ms()
            .and_then(|ms| store::utc(db, ms))
            .map_err(|_| Failure::internal())?;
        out.finish(name, &now, Some(count as usize))
    }
}
