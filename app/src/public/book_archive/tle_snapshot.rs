use crate::{Result, archive_capture, schedule::download::Extra, store};
use spacesafety_gp::{
    chrono::{DateTime, NaiveDateTime, Utc},
    tle::Record,
};
use std::{
    fs::File,
    io::{Read, Take},
    path::Path,
};

/// The callback may stage rows only. Publish after visit returns successfully.
pub(crate) struct TleSnapshot {
    pub archived: DateTime<Utc>,
    feed: Extra,
    input: Take<File>,
    prefix: String,
}

impl TleSnapshot {
    pub fn open(root: &Path, feed: Extra) -> Result<Self> {
        Self::on_day(root, feed, None)
    }
    pub fn on_day(root: &Path, feed: Extra, day: Option<&str>) -> Result<Self> {
        let path = archive_capture::latest(&root.join(feed.id()), day, "tle")?
            .ok_or_else(|| format!("missing local {} archive", feed.id()))?;
        let day = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .ok_or("missing archive day")?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("invalid archive name")?;
        let clock = stem.get(..6).ok_or("missing archive time")?;
        let archived =
            NaiveDateTime::parse_from_str(&format!("{day}T{clock}"), "%Y-%m-%dT%H%M%S")?.and_utc();
        if archived.timestamp_millis() > store::now_ms()? {
            return Err("future capture".into());
        }
        let prefix = stem
            .rsplit_once('-')
            .ok_or("missing archive digest")?
            .1
            .to_owned();
        let input = File::open(&path)?.take(32 * 1024 * 1024 + 1);
        Ok(Self {
            archived,
            feed,
            input,
            prefix,
        })
    }
    pub fn visit(
        mut self,
        visitor: impl FnMut(&str, &str, Record<'_>) -> Result<()>,
    ) -> Result<(usize, String)> {
        let (count, digest) = super::visit_tle(self.feed, &mut self.input, visitor)?;
        if self.input.limit() == 0 || self.prefix != digest[..12] {
            return Err("archive size or digest mismatch".into());
        }
        Ok((count, digest))
    }
}
