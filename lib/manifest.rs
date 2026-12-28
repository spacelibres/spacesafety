//! Parse public Starlink delivery filenames without downloading trajectories.
use crate::Result;
use std::collections::{BTreeMap, HashSet};

/// The vendor epoch is an opaque digit string. It is not the UTC trajectory start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub norad: i64,
    pub file: &'a str,
    pub delivery: &'a str,
    pub status: &'a str,
    pub vendor_epoch: &'a str,
}
impl<'a> Entry<'a> {
    pub fn parse(line: &'a str) -> Result<Self> {
        if line.len() > 16384 {
            return Err("manifest line too long".into());
        }
        let mut columns = line.split('_');
        let (
            Some("MEME"),
            Some(norad),
            Some(name),
            Some(delivery),
            Some(status),
            Some(epoch),
            Some("UNCLASSIFIED.txt"),
            None,
        ) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        )
        else {
            return Err("invalid manifest record".into());
        };
        if name.is_empty()
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || status.is_empty()
            || !status.bytes().all(|c| c.is_ascii_alphabetic())
            || [norad, delivery, epoch]
                .iter()
                .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err("invalid manifest fields".into());
        }
        let norad = norad
            .parse::<i64>()
            .map_err(|_| "invalid NORAD identifier")?;
        if !(1..=9_007_199_254_740_991).contains(&norad) {
            return Err("invalid NORAD identifier".into());
        }
        Ok(Self {
            name,
            norad,
            file: line,
            delivery,
            status,
            vendor_epoch: epoch,
        })
    }
}
pub fn valid_name(name: &str) -> bool {
    name.strip_prefix("STARLINK-")
        .is_some_and(|s| (1..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
}
/// Entries stay in source order. Duplicate NORAD numbers or names are ambiguous.
/// ```
/// use spacesafety::manifest::Manifest;
/// let m=Manifest::parse("MEME_50001_STARLINK-1_003_Operational_123_UNCLASSIFIED.txt")?;
/// assert_eq!(m.get("STARLINK-1").unwrap().norad,50001);
/// # Ok::<(),spacesafety::Error>(())
/// ```
#[derive(Debug)]
pub struct Manifest<'a> {
    entries: Vec<Entry<'a>>,
    names: BTreeMap<&'a str, usize>,
    statuses: BTreeMap<&'a str, usize>,
}
impl<'a> Manifest<'a> {
    pub fn parse(raw: &'a str) -> Result<Self> {
        if raw.len() > 4 * 1024 * 1024 {
            return Err("manifest too large".into());
        }
        let mut entries = Vec::new();
        let mut names = BTreeMap::new();
        let mut numbers = HashSet::new();
        let mut statuses = BTreeMap::new();
        for file in raw.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let e = Entry::parse(file)?;
            if !valid_name(e.name)
                || !numbers.insert(e.norad)
                || names.insert(e.name, entries.len()).is_some()
            {
                return Err("invalid or ambiguous Starlink manifest".into());
            }
            *statuses.entry(e.status).or_insert(0) += 1;
            entries.push(e);
        }
        if entries.is_empty() {
            return Err("empty manifest".into());
        }
        Ok(Self {
            entries,
            names,
            statuses,
        })
    }
    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }
    pub fn get(&self, name: &str) -> Option<&Entry<'a>> {
        self.names.get(name).map(|&i| &self.entries[i])
    }
    pub fn statuses(&self) -> &BTreeMap<&'a str, usize> {
        &self.statuses
    }
}
#[test]
fn manifest_identity_and_order() {
    let one = "MEME_50002_STARLINK-1_003_Operational_123_UNCLASSIFIED.txt";
    let two = "MEME_50001_STARLINK-2_1_Nominal_124_UNCLASSIFIED.txt";
    let raw = format!("{one}\r\n{two}\n");
    let m = Manifest::parse(&raw).unwrap();
    assert_eq!(m.entries()[0].delivery, "003");
    assert_eq!(m.get("STARLINK-2").unwrap().vendor_epoch, "124");
    assert_eq!(m.statuses()["Operational"], 1);
    for invalid in [
        format!("{one}\n{one}"),
        raw.replace("50002", "50001"),
        raw.replace("STARLINK-1", "STARLINK-2"),
        raw.replace("50002", "0"),
        raw.replace("STARLINK-1", "../x"),
        raw.replace("UNCLASSIFIED.txt", "UNCLASSIFIED.txt?x"),
    ] {
        assert!(Manifest::parse(&invalid).is_err());
    }
}
