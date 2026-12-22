//! Registered objects and scoped safety history. Never fetch file bodies here.
use super::*;
pub(super) const ALIVE: &[(&str, &str)] = &[("true", "fleet.yes"), ("false", "fleet.no")];
pub(super) const SORTS: &[(&str, &str)] = &[
    ("objectName", "fleet.name"),
    ("noradId", "NORAD"),
    ("operatorName", "fleet.title"),
    ("objectClass", "obj.class"),
    ("country", "launch.country"),
    ("alive", "fleet.alive"),
    ("maneuverability", "fleet.maneuver"),
];

const FILTER: &str = "(?1='' OR instr(upper(o.object_name),upper(?1))>0)
AND (?2='' OR o.alive=(?2='true')) AND (?3 IS NULL OR o.norad_id=?3)";
fn projection(db: &Connection) -> Api<String> {
    let (fields, join) = if db.table_exists(None, "master_object")? {
        (
            "m.cospar_id,m.object_class,m.country,m.mass_kg,m.cross_section_avg_m2,m.manufacturer",
            "LEFT JOIN master_object m ON m.norad_id=o.norad_id",
        )
    } else {
        (
            "NULL AS cospar_id,NULL AS object_class,NULL AS country,NULL AS mass_kg,NULL AS cross_section_avg_m2,NULL AS manufacturer",
            "",
        )
    };
    Ok(format!("SELECT o.id,o.object_name,o.norad_id,o.hard_body_radius AS hard_body_radius_m,o.alive,o.maneuverability,
        o.operator_id,op.name AS operator_name,{fields} FROM objects o LEFT JOIN operators op ON op.id=o.operator_id {join}"))
}
pub(super) fn query(db: &Connection, sort: &str, dir: &str) -> Api<String> {
    let key = match sort {
        "noradId" => "o.norad_id",
        "operatorName" => "operator_name COLLATE NOCASE",
        "objectClass" => "object_class COLLATE NOCASE",
        "country" => "country COLLATE NOCASE",
        "alive" => "o.alive",
        "maneuverability" => "o.maneuverability",
        _ => "o.object_name COLLATE NOCASE",
    };
    let direction = if dir == "desc" { "DESC" } else { "ASC" };
    Ok(format!(
        "{} WHERE {FILTER} ORDER BY {key} {direction} NULLS LAST,o.id LIMIT ?4 OFFSET ?5",
        projection(db)?
    ))
}
pub(super) fn total(db: &Connection, q: &str, alive: &str, norad: Option<u32>) -> Api<i64> {
    Ok(db.query_row(
        &format!("SELECT count(*) FROM objects o WHERE {FILTER}"),
        params![q, alive, norad],
        |r| r.get(0),
    )?)
}
struct Registered {
    object: fleet::Object,
    operator: String,
    name: Option<String>,
    cospar: Option<String>,
    class: Option<String>,
    country: Option<String>,
    mass: Option<f64>,
    area: Option<f64>,
    manufacturer: Option<String>,
}
impl Registered {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            object: fleet::Object::read(r)?,
            operator: r.get("operator_id")?,
            name: r.get("operator_name")?,
            cospar: r.get("cospar_id")?,
            class: r.get("object_class")?,
            country: r.get("country")?,
            mass: r.get("mass_kg")?,
            area: r.get("cross_section_avg_m2")?,
            manufacturer: r.get("manufacturer")?,
        })
    }
    fn render(&self, p: &Page<'_>, out: &mut String, detail: bool) {
        let text = |s: &Option<String>| esc(s.as_deref().filter(|s| !s.is_empty()).unwrap_or("—"));
        let mut extra = String::from(r#"<div class="sky-metrics">"#);
        let op = if let Some(name) = &self.name {
            format!(
                r#"<a href="/operators/{}">{}</a>"#,
                encode(&self.operator),
                esc(name)
            )
        } else {
            esc(&self.operator)
        };
        extra += &field(&p.t("fleet.title"), &op);
        extra += &field(&p.t("obj.class"), &text(&self.class));
        extra += &field(&p.t("launch.country"), &text(&self.country));
        if detail {
            extra += &field("COSPAR", &text(&self.cospar));
            extra += &field(&p.t("obj.mass"), &quantity(self.mass, "kg"));
            extra += &field(&p.t("obj.area"), &quantity(self.area, "m²"));
            extra += &field(&p.t("obj.maker"), &text(&self.manufacturer));
        }
        extra += "</div>";
        self.object.card(p, false, &extra, out)
    }
}
impl Page<'_> {
    pub(super) fn registered_card(&self, r: &rusqlite::Row<'_>, out: &mut String) -> Api<()> {
        Registered::read(r)?.render(self, out, false);
        Ok(())
    }
    pub(super) fn object_detail(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let obj = db
            .query_row(
                &format!("{} WHERE o.id=?1", projection(db)?),
                [id],
                Registered::read,
            )
            .optional()?
            .ok_or_else(missing)?;
        let tracks = self.filters.section == "tracks";
        let own = obj.operator == owner;
        let compare = self.filters.section == "compare";
        if (tracks || compare) && !own {
            return Err(missing());
        }
        let mut out = format!(
            r#"<nav class="sky-switch"><a href="/objects">← {}</a></nav>"#,
            self.t("obj.title")
        );
        if compare {
            out += &obj.object.heading();
        } else {
            obj.render(self, &mut out, true);
        }
        let visible = format!(
            "FROM cdms WHERE {VISIBLE} AND is_active=1 AND (object1_id=?2 OR object2_id=?2)"
        );
        let uploads = "FROM trajectories WHERE operator_id=?1 AND object_id=?2";
        let count = |scope: &str| {
            db.query_row(
                &format!("SELECT count(*) {scope}"),
                params![owner, id],
                |r| r.get::<_, i64>(0),
            )
        };
        let path = format!("/objects/{}", encode(id));
        let active = self.t("obj.active");
        let history = self.t("obj.tracks");
        write!(
            out,
            r#"<nav class="sky-switch"><a href="{path}">{active} · {}</a>"#,
            count(&visible)?
        )
        .unwrap();
        if let Some(norad) = obj.object.norad.filter(|n| *n > 0) {
            write!(
                out,
                r#"<a href="/catalogue/{norad}">{}</a>"#,
                self.t("cat.sources")
            )
            .unwrap()
        }
        if own {
            write!(
                out,
                r#"<a href="{path}?section=tracks">{history} · {}</a><a href="{path}?section=compare">{}</a>"#,
                count(uploads)?,self.t("cmp.title")
            )
            .unwrap()
        }
        if compare {
            out += "</nav>";
            self.compare_history(db, owner, id, &mut out)?;
            return Ok(out);
        }
        write!(
            out,
            r#"</nav><h2>{}</h2><div class="sky-cards">"#,
            if tracks { history } else { active }
        )
        .unwrap();
        let sql = if tracks {
            format!(
                "SELECT id,upload_type,state_source,screened_status,uploaded_at,point_count,file_format {uploads} ORDER BY seq DESC,id"
            )
        } else {
            format!("SELECT {} {visible} ORDER BY seq DESC,id", Message::FIELDS)
        };
        let mut stmt = db.prepare(&format!("{sql} LIMIT ?3 OFFSET ?4"))?;
        let mut rows = stmt.query(params![owner, id, SIZE + 1, (self.page - 1) * SIZE])?;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            n += 1;
            if n > SIZE {
                break;
            }
            if tracks {
                let text = |i: usize| -> rusqlite::Result<String> {
                    Ok(esc(row
                        .get::<_, Option<String>>(i)?
                        .as_deref()
                        .unwrap_or("—")))
                };
                let state = row.get::<_, String>(3)?;
                let status = match state.as_str() {
                    "screened" | "not_screened" | "superseded" => self.t(&format!("ops.{state}")),
                    _ => esc(&state),
                };
                let tid = row.get::<_, String>(0)?;
                write!(out,r#"<article class="sky-item"><a href="/trajectories/{}">{}<small>{} · {} · {}</small><div class="sky-metrics">{}{}</div></a>"#,
                    encode(&tid),title(&self.type_name(&row.get::<_,String>(1)?),&tid),text(2)?,text(6)?,text(4)?,
                    field(&self.t("obj.points"),&row.get::<_,Option<i64>>(5)?.map_or_else(||"—".into(),|n|n.to_string())),
                    field(&self.t("sky.local"),&status)).unwrap();
                if row.get::<_, String>(1)? == "definitive"
                    && row.get::<_, String>(2)? == "operator_ephemeris"
                {
                    write!(out,r#"<a class="sky-item-link" href="{path}?section=compare&amp;reference={}">{} · {}</a>"#,encode(&tid),self.t("cmp.ref"),esc(&tid)).unwrap()
                }
                out += "</article>";
            } else {
                self.message_card(row, &mut out)?
            }
        }
        Ok(self.finish(out, n))
    }
}
