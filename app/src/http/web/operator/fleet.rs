//! Directory metadata is shared by enrolled operators. Uploads remain owner scoped.
use super::*;

pub(super) const SORTS: &[(&str, &str)] = &[
    ("name", "fleet.name"),
    ("email", "fleet.email"),
    ("maxObjects", "fleet.max"),
];
const COLUMNS: &str = "id,name,nullif(trim(email),''),nullif(trim(phone),''),max_objects";
struct Operator {
    id: String,
    name: String,
    email: Option<String>,
    phone: Option<String>,
    limit: i64,
}
impl Operator {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            email: row.get(2)?,
            phone: row.get(3)?,
            limit: row.get(4)?,
        })
    }
    fn summary(&self, p: &Page<'_>) -> String {
        let contact = |v: &Option<String>| esc(v.as_deref().unwrap_or("—"));
        format!(
            r#"{}<div class="sky-metrics">{}{}{}</div>"#,
            title(&esc(&self.name), &self.id),
            field(&p.t("fleet.email"), &contact(&self.email)),
            field(&p.t("fleet.phone"), &contact(&self.phone)),
            field(&p.t("fleet.max"), &self.limit.to_string())
        )
    }
}

pub(super) struct Object {
    id: String,
    name: String,
    pub(super) norad: Option<i64>,
    radius: Option<f64>,
    alive: Option<bool>,
    maneuverable: Option<bool>,
}
impl Object {
    pub(super) fn heading(&self) -> String {
        title(&esc(&self.name), &self.id)
    }
    pub(super) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            name: row.get(1)?,
            norad: row.get(2)?,
            radius: row.get(3)?,
            alive: row.get(4)?,
            maneuverable: row.get(5)?,
        })
    }
    pub(super) fn card(&self, p: &Page<'_>, own: bool, extra: &str, out: &mut String) {
        let flag = |v: Option<bool>| match v {
            Some(true) => p.t("fleet.yes"),
            Some(false) => p.t("fleet.no"),
            None => "—".into(),
        };
        write!(
            out,
            r#"<article class="sky-item">{}<div class="sky-metrics">{}{}{}{}</div>"#,
            self.heading(),
            field(
                "NORAD",
                &self.norad.map_or_else(|| "—".into(), |v| v.to_string())
            ),
            field(&p.t("fleet.radius"), &quantity(self.radius, "m")),
            field(&p.t("fleet.alive"), &flag(self.alive)),
            field(&p.t("fleet.maneuver"), &flag(self.maneuverable))
        )
        .unwrap();
        *out += extra;
        if !p.path.starts_with("/objects/") {
            write!(
                out,
                r#"<a class="sky-item-link" href="/objects/{}">{}</a>"#,
                encode(&self.id),
                p.t("obj.details")
            )
            .unwrap()
        }
        if own {
            write!(
                out,
                r#"<a class="sky-item-link" href="/trajectories?q={}">{}</a>"#,
                encode(&self.id),
                p.t("sky.track")
            )
            .unwrap()
        }
        *out += "</article>";
    }
}

impl Page<'_> {
    fn fleet_search(&self, directory: bool, total: i64) -> String {
        let label = self.t(if directory { "fleet.name" } else { "sky.find" });
        let mut s = format!(
            r#"<div class="sky-toolbar"><form class="sky-switch"><input type="search" class="cs-trigger" name="q" value="{}" aria-label="{label}" placeholder="{label}">"#,
            esc(self.q)
        );
        if directory {
            s += &browse::select(self, "sort", &self.t("risk.sort"), SORTS, self.filters.sort);
            s += &browse::select(
                self,
                "dir",
                &self.t("entry.direction"),
                browse::DIRECTIONS,
                self.filters.dir,
            );
        }
        write!(s,r#"<button class="cs-trigger">{}</button><a href="{}">{}</a></form><bdi>{total}</bdi></div><div class="sky-cards">"#,self.t("nav.searchLabel"),esc(self.path),self.t("fleet.reset")).unwrap();
        s
    }
    pub(super) fn operators(&self, db: &Connection) -> Api<String> {
        let order = match self.filters.sort {
            "email" => "nullif(trim(email),'') COLLATE NOCASE",
            "maxObjects" => "max_objects",
            _ => "name COLLATE NOCASE",
        };
        let dir = if self.filters.dir == "desc" {
            "DESC"
        } else {
            "ASC"
        };
        let from = "FROM operators WHERE ?1='' OR instr(upper(name),upper(?1))>0 OR id=?1";
        let total = db.query_row(&format!("SELECT count(*) {from}"), [self.q], |r| r.get(0))?;
        let mut stmt = db.prepare(&format!(
            "SELECT {COLUMNS} {from} ORDER BY {order} {dir} NULLS LAST,id LIMIT ?2 OFFSET ?3"
        ))?;
        let mut out = self.fleet_search(true, total);
        let mut n = 0;
        for row in stmt.query_map(
            params![self.q, SIZE + 1, (self.page - 1) * SIZE],
            Operator::read,
        )? {
            n += 1;
            if n > SIZE {
                break;
            }
            let op = row?;
            write!(
                out,
                r#"<a class="sky-item" href="/operators/{}">{}</a>"#,
                encode(&op.id),
                op.summary(self)
            )
            .unwrap()
        }
        Ok(self.finish(out, n))
    }
    pub(super) fn fleet(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let op = db
            .query_row(
                &format!("SELECT {COLUMNS} FROM operators WHERE id=?1"),
                [id],
                Operator::read,
            )
            .optional()?
            .ok_or_else(missing)?;
        let own = owner == id;
        let mut out = format!(
            r#"<nav class="sky-switch"><a href="/operators">← {}</a></nav><div class="sky-item">{}</div>"#,
            self.t("fleet.title"),
            op.summary(self)
        );
        let from = "FROM objects WHERE operator_id=?1 AND (?2='' OR id=?2 OR instr(upper(object_name),upper(?2))>0 OR CAST(norad_id AS TEXT)=?2)";
        let count = |q: &str| {
            db.query_row(&format!("SELECT count(*) {from}"), params![id, q], |r| {
                r.get::<_, i64>(0)
            })
        };
        let all = count("")?;
        write!(
            out,
            r#"<div class="entry-head"><span>{}<strong>{all}</strong></span>"#,
            self.t("entry.objects")
        )
        .unwrap();
        if own {
            let uploads:i64=db.query_row("SELECT count(*) FROM trajectories WHERE operator_id=?1 AND state_source='operator_ephemeris'",[id],|r|r.get(0))?;
            write!(
                out,
                r#"<span>{}<strong>{uploads}</strong></span>"#,
                self.t("fleet.uploads")
            )
            .unwrap()
        }
        out += "</div>";
        out += &self.fleet_search(
            false,
            if self.q.is_empty() {
                all
            } else {
                count(self.q)?
            },
        );
        let mut stmt=db.prepare(&format!("SELECT id,object_name,norad_id,hard_body_radius,alive,maneuverability {from} ORDER BY object_name COLLATE NOCASE,id LIMIT ?3 OFFSET ?4"))?;
        let mut n = 0;
        for row in stmt.query_map(
            params![id, self.q, SIZE + 1, (self.page - 1) * SIZE],
            Object::read,
        )? {
            n += 1;
            if n > SIZE {
                break;
            }
            row?.card(self, own, "", &mut out)
        }
        Ok(self.finish(out, n))
    }
}
