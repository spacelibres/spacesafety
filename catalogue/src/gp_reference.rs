//! Public reference only. A match does not establish independent provenance.
use super::*;

#[derive(Serialize)]
pub struct Conflict {
    pub fields: Vec<&'static str>,
    pub reference: &'static str,
    pub relation: Option<&'static str>,
}
pub(super) struct Public<'a> {
    db: &'a Connection,
    query: Option<Statement<'a>>,
    relation: Option<&'static str>,
    unavailable: Option<&'static str>,
}
impl<'a> Public<'a> {
    pub(super) fn new(db: &'a Connection) -> Self {
        Self {
            db,
            query: None,
            relation: None,
            unavailable: None,
        }
    }
    fn prepare(&mut self) -> Result<Option<&'static str>> {
        let db = self.db;
        if !db.table_exists(None, "ct_gp")? || !db.table_exists(None, "ct_satcat")? {
            return Ok(Some("missing_table"));
        }
        let view:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='view' AND name='ct_all_gp')",[],|r|r.get(0))?;
        let table = if view { "ct_all_gp" } else { "ct_gp" };
        let columns_gp = "epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar,intl,classification";
        if !columns(
            db,
            "ct_satcat",
            &["norad", "intl", "center", "orbit_type", "decay"],
        )? || !columns(
            db,
            table,
            &columns_gp.split(',').chain(["norad"]).collect::<Vec<_>>(),
        )? {
            return Ok(Some("missing_column"));
        }
        let cols = columns_gp
            .split(',')
            .map(|c| format!("g.{c}"))
            .collect::<Vec<_>>()
            .join(",");
        self.query=Some(db.prepare(&format!("SELECT {cols},s.intl,s.center,s.orbit_type,s.decay
            FROM main.{table} g LEFT JOIN main.ct_satcat s ON s.norad=g.norad WHERE g.norad=?1 LIMIT 2"))?);
        self.relation = Some(table);
        Ok(None)
    }
    pub(super) fn read(&mut self, o: &fusion::Object) -> Result<Evidence> {
        if self.query.is_none() && self.unavailable.is_none() {
            self.unavailable = self.prepare()?;
        }
        match self.query.as_mut() {
            Some(query) => check(query, o),
            None => Ok(Evidence::reject(
                self.unavailable.ok_or("missing reference state")?,
            )),
        }
    }
    pub(super) fn compare(
        &mut self,
        o: &fusion::Object,
        a: &MeanElements,
        b: &MeanElements,
    ) -> Result<Conflict> {
        let fields = a
            .differing_parameters(b)
            .map_err(|_| "invalid same-epoch pair")?;
        let r = self.read(o)?;
        let reference = match r.elements {
            None => r.state,
            Some(e) if e.epoch != a.epoch => "different_epoch",
            Some(e) if e == *a => "matches_track",
            Some(e) if e == *b => "matches_book",
            _ => "matches_neither",
        };
        Ok(Conflict {
            fields,
            reference,
            relation: self.relation,
        })
    }
}

fn check(q: &mut Statement<'_>, o: &fusion::Object) -> Result<Evidence> {
    let mut rows = q.query([o.norad_id])?;
    let Some(row) = rows.next()? else {
        return Ok(Evidence::reject("no_match"));
    };
    let text = |i: usize| row.get_ref(i).ok()?.as_str().ok().map(str::trim);
    let Some(id) = o.value("cospar_id").filter(|s| fusion::complete_cospar(s)) else {
        return Ok(Evidence::reject("unconfirmed_identity"));
    };
    if text(9) != Some(id) || text(11) != Some(id) {
        return Ok(Evidence::reject("identity_conflict"));
    }
    if text(10) != Some("U")
        || text(12) != Some("EA")
        || text(13) != Some("ORB")
        || !(matches!(row.get_ref(14)?, ValueRef::Null) || text(14) == Some(""))
    {
        return Ok(Evidence::reject("ineligible_reference"));
    }
    let Some(epoch) = text(0).and_then(|s| s.parse().ok()) else {
        return Ok(Evidence::reject("invalid_epoch"));
    };
    let Ok(e) = parameters(row, o.norad_id, epoch) else {
        return Ok(Evidence::reject("invalid_elements"));
    };
    if rows.next()?.is_some() {
        return Ok(Evidence::reject("ambiguous"));
    }
    if e.ephemeris_type != 0 || Orbit::from_gp(&e).is_err() {
        return Ok(Evidence::reject("invalid_elements"));
    }
    Ok(Evidence {
        state: "available",
        elements: Some(e),
    })
}
