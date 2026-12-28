use super::*;
use spacesafety::encounter::Sample;
use spacesafety_gp::{Elements, MeanElements};

pub(super) fn has_selected(db: &Connection) -> Result<bool> {
    Ok(db.table_exists(None, "catalog")?
        && db.table_exists(None, "objects")?
        && db.table_exists(None, "trajectories")?)
}

pub(super) fn context(db: &Connection, id: u32) -> Result<(Context, bool)> {
    for (table, sql) in [
        (
            "ct_satcat",
            "SELECT kind,period,decay IS NOT NULL AND trim(decay)<>'' FROM ct_satcat WHERE norad=?",
        ),
        (
            "satcat",
            "SELECT object_type,period,decay_date IS NOT NULL AND trim(decay_date)<>'' FROM satcat WHERE norad_id=?",
        ),
    ] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let Some((kind, period, decay)) = db
            .prepare(sql)?
            .query_row([id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<f64>>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })
            .optional()?
        else {
            continue;
        };
        let axis = period
            .filter(|p| *p > 0.)
            .map(|p| (398600.4418_f64 * (p * 60. / std::f64::consts::TAU).powi(2)).cbrt())
            .filter(|a| a.is_finite());
        return Ok((
            Context {
                uncontrolled: matches!(
                    kind.as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_uppercase()
                        .as_str(),
                    "DEB" | "R/B" | "DEBRIS" | "ROCKET BODY"
                ),
                semi_major_axis_km: axis,
            },
            decay,
        ));
    }
    Ok((Context::default(), false))
}

// Cubic Hermite interpolation using both endpoint velocities. Preserve the
// sub-ms component separately instead of rounding a Unix timestamp to f64.
pub(super) fn position(samples: &[Sample], t: DateTime<Utc>) -> Option<[f64; 3]> {
    let ms = t.timestamp_millis();
    let sub = t.timestamp_subsec_nanos() % 1_000_000;
    let end = samples.partition_point(|s| s.epoch_ms <= ms);
    let a = samples.get(end.checked_sub(1)?)?;
    if a.epoch_ms == ms && sub == 0 {
        return Some(a.state.r);
    }
    let b = samples.get(end)?;
    let span = b.epoch_ms.checked_sub(a.epoch_ms)?;
    if !(1..=120000).contains(&span) {
        return None;
    }
    let u = (ms.checked_sub(a.epoch_ms)? as f64 + sub as f64 * 1e-6) / span as f64;
    let dt = span as f64 / 1000.;
    Some(std::array::from_fn(|i| {
        a.state.r[i]
            + (b.state.r[i] - a.state.r[i]) * u * u * (3. - 2. * u)
            + dt * u * (1. - u) * ((1. - u) * a.state.v[i] - u * b.state.v[i])
    }))
}

fn tle(
    raw: &str,
    id: u32,
    epoch: DateTime<Utc>,
    name: &str,
    object: Option<&fusion::Object>,
) -> std::result::Result<MeanElements, &'static str> {
    const INVALID: &str = "invalid_tle_or_identity";
    let mut lines = raw.lines().filter(|line| !line.trim().is_empty());
    let last = lines.next_back().ok_or(INVALID)?;
    let first = lines.next_back().ok_or(INVALID)?;
    if lines.count() > 1 {
        return Err(INVALID);
    }
    let (actual, cospar) = spacesafety_gp::tle::identity(first);
    if actual != Some(id) {
        return Err(INVALID);
    }
    let xp = name == "spacebook-xp-tle";
    let exact = if name == "space-track" {
        spacesafety_gp::checked_tle_epoch(id, first, last).map_err(|_| INVALID)?
    } else {
        let r = spacesafety_gp::tle::inspect(first, last).map_err(|_| INVALID)?;
        if (r.ephemeris_type == 4) != xp {
            return Err("model_mismatch");
        }
        r.epoch
    };
    if (exact - epoch)
        .num_nanoseconds()
        .is_none_or(|v| v.unsigned_abs() >= 1_000_000)
    {
        return Err(INVALID);
    }
    if let Some(o) = object {
        let provider = if name == "space-track" {
            "space-track"
        } else {
            "spacebook"
        };
        if o.quarantine.contains_key(provider) {
            return Err("quarantined");
        }
        let expected = o
            .value("cospar_id")
            .filter(|s| fusion::complete_cospar(s))
            .ok_or("unconfirmed_identity")?;
        if cospar.as_deref().ok_or("unconfirmed_identity")? != expected {
            return Err("identity_conflict");
        }
    }
    if xp {
        return Err("unsupported_xp");
    }
    let elements =
        Elements::from_tle(None, first.as_bytes(), last.as_bytes()).map_err(|_| INVALID)?;
    if elements.norad_id != u64::from(id) {
        return Err(INVALID);
    }
    Ok(MeanElements {
        epoch: exact,
        ..MeanElements::from(&elements)
    })
}

fn legacy(
    db: &Connection,
    id: u32,
    object: Option<&fusion::Object>,
    s: &mut Sources,
    store: crate::feeds::FileStore,
) -> Result<()> {
    if !db.table_exists(None, "object_sources")? {
        return Ok(());
    }
    let mut query = db.prepare(
        "SELECT source_id,epoch FROM object_sources WHERE norad_id=? ORDER BY source_id LIMIT 65",
    )?;
    let mut rows = query.query([id])?;
    let mut seen = BTreeSet::new();
    while let Some(r) = rows.next()? {
        let name = r.get_ref(0)?.as_str()?;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err("invalid ledger provider".into());
        }
        if !seen.insert(name.to_owned()) {
            return Err("duplicate ledger provider".into());
        }
        if s.items.contains_key(name) {
            continue;
        }
        if !matches!(
            name,
            "space-track" | "spacebook-omm" | "spacebook-entity-tle" | "spacebook-xp-tle"
        ) {
            s.reject(name, "no_supported_elements");
            continue;
        }
        let Some(epoch) = r.get::<_, Option<String>>(1)?.and_then(|v| v.parse().ok()) else {
            s.reject(name, "invalid_epoch");
            continue;
        };
        if !db.table_exists(Some(store.schema()), "trajectory_files")?
            || !db.table_exists(None, "objects")?
            || !db.table_exists(None, "trajectories")?
        {
            s.reject(name, "missing_trajectory");
            continue;
        }
        // The old bulk importer selected a catalog upload via a directory
        // pointer. Older definitive snapshots may have no directory at all.
        let selected = if db.table_exists(None, "catalog")? {
            "(EXISTS(SELECT 1 FROM catalog c WHERE c.object_id=o.id AND c.state_source=t.state_source AND c.trajectory_id=t.id)
              OR (t.upload_type='definitive' AND NOT EXISTS(SELECT 1 FROM catalog c WHERE c.object_id=o.id AND c.state_source=t.state_source)))"
        } else {
            "t.upload_type='definitive'"
        };
        let mut stmt = db.prepare(&format!(
            "SELECT f.file_text FROM objects o
            JOIN trajectories t ON t.object_id=o.id AND t.operator_id=o.operator_id
            JOIN {}.trajectory_files f ON f.trajectory_id=t.id
            WHERE o.norad_id=? AND t.state_source=? AND t.upload_type IN ('definitive','catalog')
            AND t.file_format='tle' AND {selected}
            AND length(CAST(f.file_text AS BLOB)) BETWEEN 139 AND 1024 LIMIT 2",
            store.schema()
        ))?;
        let mut files = stmt.query(rusqlite::params![id, name])?;
        let Some(row) = files.next()? else {
            s.reject(name, "missing_trajectory");
            continue;
        };
        let g = tle(row.get_ref(0)?.as_str()?, id, epoch, name, object);
        if files.next()?.is_some() {
            s.reject(name, "ambiguous");
        } else {
            match g {
                Ok(g) => {
                    s.items.insert(name.into(), Input::Elements(g));
                }
                Err(reason) => s.reject(name, reason),
            }
        }
    }
    Ok(())
}

pub(super) fn append(
    db: &Connection,
    id: u32,
    object: Option<&fusion::Object>,
    s: &mut Sources,
    store: crate::feeds::FileStore,
    profile: bool,
) -> Result<()> {
    legacy(db, id, object, s, store)?;
    if !has_selected(db)? {
        return Ok(());
    }
    let mut stmt=db.prepare("SELECT t.id,t.operator_id,t.file_format FROM objects o JOIN catalog c ON c.object_id=o.id
        JOIN trajectories t ON t.id=c.trajectory_id AND t.object_id=o.id AND t.operator_id=o.operator_id AND t.state_source=c.state_source
        WHERE o.norad_id=? AND c.state_source='operator_ephemeris' AND t.upload_type='definitive' LIMIT 2")?;
    let mut rows = stmt.query([id])?;
    let Some(r) = rows.next()? else { return Ok(()) };
    let key = r.get::<_, String>(0)?;
    let owner = r.get::<_, String>(1)?;
    let format = r.get::<_, String>(2)?;
    let label = "operator_ephemeris";
    if rows.next()?.is_some() {
        s.reject(label, "ambiguous");
        return Ok(());
    }
    if !matches!(
        format.as_str(),
        "ocm" | "itc" | "oem" | "utc" | "nasa" | "jspoc"
    ) {
        s.reject(label, "unsupported_format");
        return Ok(());
    }
    if db.table_exists(None, "itc_origins")?
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM itc_origins WHERE trajectory_id=? AND norad_id IS NOT ?)",
            rusqlite::params![key, id],
            |r| r.get(0),
        )?
    {
        s.reject(label, "identity_conflict");
        return Ok(());
    }
    let Some((_, g)) = agreement::reference(&s.inputs()) else {
        s.reject(label, "no_reference");
        return Ok(());
    };
    let Ok(samples) = crate::feeds::owned_from(db, &key, &owner, store) else {
        s.reject(label, "invalid_arc");
        return Ok(());
    };
    if profile {
        s.arc = Some(arcs::Trace::read(id, &format, &samples, s)?);
    }
    if let Some(position_km) = position(&samples, g.epoch) {
        s.items.insert(
            label.into(),
            Input::Sample {
                norad_id: id.into(),
                utc: g.epoch,
                position_km,
            },
        );
    } else {
        s.reject(label, "outside_arc_or_gap")
    }
    Ok(())
}
