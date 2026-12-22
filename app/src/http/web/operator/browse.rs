//! The HTML and attachment paths iterate exactly the same scoped projections.
use super::*;
const BANDS: &[(&str, &str)] = &[
    ("high", "risk.high"),
    ("medium", "risk.medium"),
    ("low", "risk.low"),
    ("unknown", "risk.unknown"),
];
const SORTS: &[(&str, &str)] = &[
    ("pc", "ops.pc"),
    ("miss", "risk.miss"),
    ("tca", "TCA"),
    ("messages", "risk.messages"),
];
pub(super) const DIRECTIONS: &[(&str, &str)] = &[("asc", "↑"), ("desc", "↓")];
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
    Published,
    Objects,
    None,
}
#[derive(Clone, Copy)]
pub(in crate::http::web) struct Filters {
    kind: Kind,
    alive: &'static str,
    norad: Option<u32>,
    pub(super) section: &'static str,
    risk: &'static str,
    pub(super) sort: &'static str,
    pub(super) dir: &'static str,
    upload: &'static str,
    status: &'static str,
}
impl Filters {
    pub(in crate::http::web) fn parse(path: &str, args: &Words) -> Api<Self> {
        let kind = match path {
            "/" | "/trajectories" | "/screening" => Kind::Tracks,
            "/conjunctions" => Kind::Events,
            "/published" => Kind::Published,
            "/cdms" => Kind::Messages,
            "/objects" => Kind::Objects,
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
            alive: choice(
                "alive",
                if kind == Kind::Objects {
                    super::objects::ALIVE
                } else {
                    &[]
                },
            )?,
            norad: if kind == Kind::Objects {
                args.get("norad")
                    .filter(|s| !s.is_empty())
                    .map(|v| {
                        if v.len() > 9 || !v.bytes().all(|b| b.is_ascii_digit()) {
                            return Err(Failure::bad("invalid NORAD"));
                        }
                        v.parse().map_err(|_| Failure::bad("invalid NORAD"))
                    })
                    .transpose()?
            } else {
                None
            },
            section: choice(
                "section",
                if path.starts_with("/objects/") {
                    &[("tracks", "fleet.uploads"), ("compare", "cmp.title")]
                } else {
                    &[]
                },
            )?,
            risk: choice(
                "risk",
                if matches!(kind, Kind::Published | Kind::Messages) {
                    BANDS
                } else {
                    &[]
                },
            )?,
            sort: choice(
                "sort",
                match path {
                    "/published" => SORTS,
                    "/operators" => super::fleet::SORTS,
                    "/objects" => super::objects::SORTS,
                    _ => &[],
                },
            )?,
            dir: choice(
                "dir",
                if matches!(path, "/published" | "/operators" | "/objects") {
                    DIRECTIONS
                } else {
                    &[]
                },
            )?,
            upload,
            status,
        })
    }
    pub(in crate::http::web) fn hidden(self) -> String {
        format!(
            r#"<input type="hidden" name="upload_type" value="{}"><input type="hidden" name="status" value="{}"><input type="hidden" name="risk" value="{}"><input type="hidden" name="sort" value="{}"><input type="hidden" name="dir" value="{}"><input type="hidden" name="alive" value="{}"><input type="hidden" name="norad" value="{}"><input type="hidden" name="section" value="{}">"#,
            self.upload,
            self.status,
            self.risk,
            self.sort,
            self.dir,
            self.alive,
            self.norad.map_or_else(String::new, |v| v.to_string()),
            self.section
        )
    }
    fn sql(self, db: &Connection, upcoming: bool) -> Api<(&'static str, String)> {
        let t = thresholds();
        let band = |col: &str| {
            format!(
                "CASE WHEN {col} IS NULL OR {col} NOT BETWEEN 0 AND 1 THEN 'unknown' WHEN {col}>={:e} THEN 'high' WHEN {col}>={:e} THEN 'medium' ELSE 'low' END",
                t.high(),
                t.medium()
            )
        };
        Ok(match self.kind{
Kind::Objects=>("objects",super::objects::query(db,self.sort,self.dir)?),
Kind::Published=>{
let order=match self.sort{"miss"=>"min_range_km","messages"=>"message_count","tca"=>"tca",_=>"CASE WHEN pc BETWEEN 0 AND 1 THEN pc END"};
let dir=match self.dir{"asc"=>"ASC","desc"=>"DESC",_ if matches!(self.sort,"miss"|"tca")=>"ASC",_=>"DESC"};
let priority=if self.sort.is_empty(){"is_active DESC,"}else{""};
let future=if upcoming{"AND julianday(tca)>=julianday('now')"}else{""};
let band=band("pc");
("published",format!("{} SELECT cdm_id AS id,created,tca,pc,min_range_km,message_count,sat1_norad,sat1_name,sat2_norad,sat2_name,{band} AS band,julianday(tca)>=julianday('now') AS is_active
FROM ranked JOIN space_track_cdm_public USING(cdm_id) WHERE rn=1 {future}
AND (?2='' OR cdm_id=?2 OR instr(upper(sat1_name),upper(?2))>0 OR instr(upper(sat2_name),upper(?2))>0 OR CAST(sat1_norad AS TEXT)=?2 OR CAST(sat2_norad AS TEXT)=?2)
AND (?5='' OR {band}=?5) ORDER BY {priority}{order} {dir} NULLS LAST,tca,cdm_id LIMIT ?6 OFFSET ?7",conjunctions::PUBLIC_CLUSTERS))
},
            Kind::Tracks=>("trajectories","SELECT t.id,coalesce(o.object_name,t.object_id) AS object_name,t.upload_type,t.file_format,t.uploaded_at,t.start_at,t.end_at,t.screened_status,t.state_source,t.point_count,t.object_id,o.norad_id
               FROM trajectories t LEFT JOIN objects o ON o.id=t.object_id AND o.operator_id=t.operator_id
               WHERE t.operator_id=?1 AND (?2='' OR instr(upper(coalesce(o.object_name,'')),upper(?2))>0 OR t.id=?2 OR t.object_id=?2 OR CAST(o.norad_id AS TEXT)=?2)
               AND (?3='' OR t.upload_type=?3) AND (?4='' OR t.screened_status=?4)
               ORDER BY t.seq DESC,t.id LIMIT ?6 OFFSET ?7".into()),
            Kind::Events=>("events","SELECT id,object1_name,object2_name,updated_time,creation_time,first_cdm_tca_gps_nanos
               FROM events WHERE (operator1_id=?1 OR operator2_id=?1)
               AND (?2='' OR id=?2 OR instr(upper(object1_name),upper(?2))>0 OR instr(upper(object2_name),upper(?2))>0)
               ORDER BY updated_time DESC,id LIMIT ?6 OFFSET ?7".into()),
            Kind::Messages=>("cdms",format!("SELECT {},{band} AS band FROM cdms WHERE {VISIBLE} AND (?5='' OR {band}=?5)
                AND (?2='' OR id=?2 OR event_id=?2 OR trajectory1_id=?2 OR trajectory2_id=?2 OR instr(upper(object1_name),upper(?2))>0 OR instr(upper(object2_name),upper(?2))>0)
                AND (?4='' OR is_active=(?4='active')) ORDER BY seq DESC,id LIMIT ?6 OFFSET ?7",Message::FIELDS,band=band("probability_of_collision"))),
            Kind::None=>return Err(missing()),
        })
    }
}
pub(super) fn select(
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
            match *key {
                "NORAD" | "TCA" | "↑" | "↓" => key.to_string(),
                _ => page.t(key),
            }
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
            ("alive", self.filters.alive),
            ("section", self.filters.section),
            ("risk", self.filters.risk),
            ("sort", self.filters.sort),
            ("dir", self.filters.dir),
            (
                "upcoming",
                if self.filters.kind == Kind::Published && self.upcoming {
                    "1"
                } else {
                    ""
                },
            ),
            ("upload_type", self.filters.upload),
            ("status", self.filters.status),
        ] {
            if !v.is_empty() {
                write!(s, "&amp;{k}={}", encode(v)).unwrap()
            }
        }
        if let Some(id) = self.filters.norad {
            write!(s, "&amp;norad={id}").unwrap()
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
        if self.filters.kind == Kind::Objects {
            write!(out,r#"<input class="cs-trigger" name="norad" inputmode="numeric" maxlength="9" aria-label="NORAD" placeholder="NORAD" value="{}">"#,self.filters.norad.map_or_else(String::new,|v|v.to_string())).unwrap();
            out += &select(
                self,
                "alive",
                &self.t("fleet.alive"),
                super::objects::ALIVE,
                self.filters.alive,
            );
            out += &select(
                self,
                "sort",
                &self.t("risk.sort"),
                super::objects::SORTS,
                self.filters.sort,
            );
            out += &select(self, "dir", "↕", DIRECTIONS, self.filters.dir);
            write!(out, r#"<a href="/objects">{}</a>"#, self.t("fleet.reset")).unwrap()
        }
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
        if matches!(self.filters.kind, Kind::Messages | Kind::Published) {
            out += &select(self, "risk", &self.t("risk.all"), BANDS, self.filters.risk)
        }
        if self.filters.kind == Kind::Published {
            out += &select(
                self,
                "upcoming",
                &self.t("risk.dates"),
                &[("1", "risk.upcoming")],
                if self.upcoming { "1" } else { "" },
            );
            out += &select(self, "sort", &self.t("risk.sort"), SORTS, self.filters.sort);
            out += &select(self, "dir", "↕", DIRECTIONS, self.filters.dir);
        }
        write!(out,r#"<button class="cs-trigger">{}</button></form><nav class="sky-switch"><a href="?export=csv{}">CSV ↓</a><a href="?export=json{}">JSON ↓</a></nav></div>"#,self.t("nav.searchLabel"),self.suffix(),self.suffix()).unwrap();
        if self.path == "/objects" {
            write!(out,r#"<nav class="sky-switch"><a href="/statistics">{}</a><a href="/browse">{}</a><a href="/models">{}</a></nav>"#,self.t("pop.stats"),self.t("pop.browse"),self.t("mesh.title")).unwrap();
        }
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
        let mut rows = if self.filters.kind == Kind::Objects {
            stmt.query(params![
                self.q,
                self.filters.alive,
                self.filters.norad,
                limit + 1,
                offset
            ])?
        } else {
            stmt.query(params![
                owner,
                self.q,
                self.filters.upload,
                self.filters.status,
                self.filters.risk,
                limit + 1,
                offset
            ])?
        };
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
        if self.filters.kind == Kind::Published
            && !db.table_exists(None, "space_track_cdm_public")?
        {
            return Ok(self.t("sky.unavailable"));
        }
        let (_, sql) = self.filters.sql(db, self.upcoming)?;
        let mut stmt = db.prepare(&sql)?;
        let mut out = self.controls();
        if self.filters.kind == Kind::Objects {
            write!(
                out,
                "<p>{} · {}</p>",
                self.t("entry.objects"),
                super::objects::total(db, self.q, self.filters.alive, self.filters.norad)?
            )
            .unwrap()
        }
        out += r#"<div class="sky-cards">"#;
        let count = self.each(&mut stmt, owner, SIZE, (self.page - 1) * SIZE, |r| {
            match self.filters.kind {
                Kind::Objects => self.registered_card(r, &mut out)?,
                Kind::Tracks => self.upload_card(db, owner, r, &mut out)?,
                Kind::Published => self.public_card(r, &mut out)?,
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
        if self.filters.kind == Kind::Published
            && !db.table_exists(None, "space_track_cdm_public")?
        {
            return Err(Failure(
                503,
                "unavailable",
                "public CDM feed unavailable".into(),
                json!({}),
            ));
        }
        let (name, sql) = self.filters.sql(db, self.upcoming)?;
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
