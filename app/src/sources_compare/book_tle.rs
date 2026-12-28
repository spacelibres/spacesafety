//! Read published Spacebook TLE files for an existing selection, without
//! creating an extra spacecraft, trajectory, identity or catalogue vote.
use super::*;
use crate::{archive_capture, public::book_archive, schedule::download::Extra};
use spacesafety_gp::{Elements, MeanElements, Orbit, chrono::Duration};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone)]
struct Record {
    cospar: Option<String>,
    epoch: DateTime<Utc>,
    gp: Option<MeanElements>,
}
#[derive(Default)]
struct FileSet {
    records: BTreeMap<u32, Record>,
    info: Value,
}
pub(super) struct Archives {
    entity: FileSet,
    xp: FileSet,
}

#[cfg(test)]
fn pair(xp: bool, a: &str, b: &str) -> Result<(u32, Record)> {
    let r = spacesafety_gp::tle::inspect(a, b).map_err(|_| "invalid TLE")?;
    if xp != (r.ephemeris_type == 4) {
        return Err("wrong model".into());
    }
    Ok(convert(a, b, r))
}
fn convert(a: &str, b: &str, r: spacesafety_gp::tle::Record<'_>) -> (u32, Record) {
    let (id, cospar, epoch) = (r.norad_id, r.cospar_id, r.epoch);
    let gp = if r.ephemeris_type == 4 {
        None
    } else {
        Elements::from_tle(None, a.as_bytes(), b.as_bytes())
            .ok()
            .and_then(|e| {
                let g = MeanElements {
                    epoch,
                    ..MeanElements::from(&e)
                };
                (g.norad_id == u64::from(id) && g.ephemeris_type == 0 && Orbit::from_gp(&g).is_ok())
                    .then_some(g)
            })
    };
    (id, Record { cospar, epoch, gp })
}

impl FileSet {
    fn read(root: &Path, feed: Extra, ids: &BTreeSet<u32>) -> Result<Self> {
        let path = archive_capture::latest(&root.join(feed.id()), None, "tle")?
            .ok_or_else(|| format!("missing local {} archive", feed.id()))?;
        const LIMIT: u64 = 32 * 1024 * 1024;
        let mut input = File::open(&path)?.take(LIMIT + 1);
        let xp = feed == Extra::Xp;
        let mut records = BTreeMap::new();

        let (mut earliest, mut latest) = (None, None);
        let mut invalid = 0;
        let mut missing_identity = 0;
        let day = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .ok_or("missing archive day")?;
        let clock = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.get(..6))
            .ok_or("missing archive time")?;
        let archived = spacesafety_gp::chrono::NaiveDateTime::parse_from_str(
            &format!("{day}T{clock}"),
            "%Y-%m-%dT%H%M%S",
        )?
        .and_utc();
        let mut later = 0usize;
        let mut older = 0usize;
        let (count, digest) = book_archive::visit_tle(feed, &mut input, |a, b, record| {
            let (id, r) = convert(a, b, record);
            earliest = Some(earliest.map_or(r.epoch, |t: DateTime<Utc>| t.min(r.epoch)));
            latest = Some(latest.map_or(r.epoch, |t: DateTime<Utc>| t.max(r.epoch)));
            invalid += usize::from(!xp && r.gp.is_none());
            missing_identity += usize::from(r.cospar.is_none());
            later += usize::from(r.epoch > archived);
            older += usize::from(archived - r.epoch > Duration::days(7));
            if ids.contains(&id) {
                records.insert(id, r);
            }
            Ok(())
        })?;
        if input.limit() == 0
            || !path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(&format!("-{}", &digest[..12])))
        {
            return Err("archive size or digest mismatch".into());
        }
        let info = json!({"feed":feed.id(),"model_type":if xp{4}else{0},"pairs":count,
            "matched_norad":records.len(),"invalid_gp":(!xp).then_some(invalid),"missing_cospar":missing_identity,
            "archived_utc":archived,"later_than_archive":later,"older_than_seven_days_at_archive":older,
            "earliest_epoch":earliest,"latest_epoch":latest,"sha256":digest,"propagation_supported":!xp});
        Ok(Self { records, info })
    }
}

impl Archives {
    pub fn open(root: &Path, ids: &[u32]) -> Result<Self> {
        let selected = ids.iter().copied().collect();
        Ok(Self {
            entity: FileSet::read(root, Extra::Tle, &selected)?,
            xp: FileSet::read(root, Extra::Xp, &selected)?,
        })
    }
    pub fn report(&self) -> Value {
        json!({"entity":self.entity.info,"xp":self.xp.info})
    }
    pub fn append(&self, id: u32, object: Option<&fusion::Object>, sources: &mut Sources) {
        for (name, file, xp) in [
            ("spacebook-entity-tle", &self.entity, false),
            ("spacebook-xp-tle", &self.xp, true),
        ] {
            let Some(r) = file.records.get(&id) else {
                continue;
            };
            let identity = object
                .and_then(|o| o.value("cospar_id"))
                .filter(|s| fusion::complete_cospar(s));
            let reason = if object.is_some_and(|o| o.quarantine.contains_key("spacebook")) {
                "quarantined"
            } else if identity.is_none() || r.cospar.is_none() {
                "unconfirmed_identity"
            } else if identity != r.cospar.as_deref() {
                "identity_conflict"
            } else if xp {
                "unsupported_xp"
            } else if let Some(g) = r.gp {
                sources.items.insert(name.into(), Input::Elements(g));
                continue;
            } else {
                "invalid_elements"
            };
            sources.reject(name, reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753";
    const B: &str = "2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667";
    #[test]
    fn exact_epoch_and_separate_models() -> Result<()> {
        let (id, r) = pair(false, A, B)?;
        assert_eq!(id, 5);
        assert_eq!(r.cospar.as_deref(), Some("1958-002B"));
        assert_eq!(
            r.gp.unwrap().epoch,
            spacesafety_gp::checked_tle_epoch(id, A, B).unwrap()
        );
        let (_, xp) = pair(true, &A.replace("4 0  4753", "4 4  4757"), B)?;
        assert!(xp.gp.is_none());
        assert!(pair(false, &A.replace("00179", "01366"), B).is_err());
        let root = tempfile::tempdir()?;
        assert!(Archives::open(root.path(), &[5]).is_err());
        Ok(())
    }
    #[test]
    fn rejects_wrong_identity_and_xp() -> Result<()> {
        let mut db = crate::catalogue_object::coverage::elements::tests::sample()?;
        let tx = db.transaction()?;
        let object = query::identity(&tx, 42)?.unwrap();
        let (_, mut r) = pair(false, A, B)?;
        let mut sets = Archives {
            entity: FileSet::default(),
            xp: FileSet::default(),
        };
        sets.entity.records.insert(42, r.clone());
        r.cospar = Some("2020-001A".into());
        sets.xp.records.insert(42, r);
        let mut s = Sources::default();
        sets.append(42, Some(&object), &mut s);
        assert_eq!(s.rejected["spacebook-entity-tle"], "identity_conflict");
        assert_eq!(s.rejected["spacebook-xp-tle"], "unsupported_xp");
        assert!(s.items.values().all(|v| matches!(v, Input::Unavailable)));
        Ok(())
    }
}
