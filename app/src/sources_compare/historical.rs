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

fn tle(raw: &str, id: u32, epoch: DateTime<Utc>) -> Option<MeanElements> {
    let mut lines = raw.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next()?;
    let a = if first.starts_with("1 ") {
        first
    } else {
        lines.next()?
    };
    let b = lines.next()?;
    if lines.next().is_some() || a.len() != 69 || b.len() != 69 || !a.is_ascii() || !b.is_ascii() {
        return None;
    }
    let g = MeanElements::from(&Elements::from_tle(None, a.as_bytes(), b.as_bytes()).ok()?);
    (g.norad_id == u64::from(id) && (g.epoch - epoch).num_nanoseconds()?.unsigned_abs() < 1_000_000)
        .then_some(g)
}

fn legacy(db: &Connection, id: u32, s: &mut Sources) -> Result<()> {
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
        if !matches!(name, "space-track" | "spacebook-omm" | "spacebook-xp-tle") {
            s.reject(name, "no_supported_elements");
            continue;
        }
        let Some(epoch) = r.get::<_, Option<String>>(1)?.and_then(|v| v.parse().ok()) else {
            s.reject(name, "invalid_epoch");
            continue;
        };
        if !db.table_exists(None, "trajectory_files")?
            || !db.table_exists(None, "objects")?
            || !db.table_exists(None, "trajectories")?
        {
            s.reject(name, "missing_trajectory");
            continue;
        }
        let mut stmt=db.prepare("SELECT f.file_text FROM objects o JOIN trajectories t ON t.object_id=o.id AND t.operator_id=o.operator_id JOIN trajectory_files f ON f.trajectory_id=t.id WHERE o.norad_id=? AND t.state_source=? AND t.upload_type='definitive' AND length(CAST(f.file_text AS BLOB)) BETWEEN 139 AND 1024 LIMIT 2")?;
        let mut files = stmt.query(rusqlite::params![id, name])?;
        let Some(row) = files.next()? else {
            s.reject(name, "missing_trajectory");
            continue;
        };
        let g = tle(row.get_ref(0)?.as_str()?, id, epoch);
        if files.next()?.is_some() {
            s.reject(name, "ambiguous");
        } else if let Some(g) = g {
            s.items.insert(name.into(), Input::Elements(g));
        } else {
            s.reject(name, "invalid_tle_or_identity");
        }
    }
    Ok(())
}

pub(super) fn append(db: &Connection, id: u32, s: &mut Sources, profile: bool) -> Result<()> {
    legacy(db, id, s)?;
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
    let Ok(samples) = crate::feeds::owned_samples(db, &key, &owner) else {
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
