//! Validated Spacebook archives that must not replace the public GP tables.
use super::{Batch, upload};
use crate::{Result, public::Hashed, schedule::download::Extra};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{self, BufRead, BufReader, Read, Write},
};

const MIB: usize = 1024 * 1024;

fn record(bytes: &[u8], feed: Extra) -> Result<Option<(String, bool)>> {
    let row: Value = serde_json::from_slice(bytes)?;
    let obj = row.as_object().ok_or("expected catalogue row")?;
    let key = match feed {
        Extra::Details => "noradId",
        Extra::Supplemental => "id",
        _ => return Err("unexpected JSON source".into()),
    };
    let signature = if feed == Extra::Details {
        obj.contains_key("discosMsg")
    } else {
        obj.contains_key("status") && !obj.contains_key("noradId")
    };
    Ok(match obj.get(key) {
        Some(Value::Number(n)) => Some((n.to_string(), signature)),
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 128 => {
            Some((s.trim().to_owned(), signature))
        }
        Some(Value::Null) | None => None,
        _ => return Err("invalid catalogue key".into()),
    })
}

// Keep separators verbatim. Only release a record to disk after parsing the
// complete object and checking every string, even escaped or duplicate keys.
fn json(feed: Extra, input: &mut dyn Read, out: &mut dyn Write) -> Result<usize> {
    let mut row = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
    let mut escaped = false;
    let mut opened = false;
    let mut ended = false;
    let mut want = true;
    let mut ids = BTreeSet::new();
    let mut n = 0;
    let mut identified = false;
    let mut reader = BufReader::new(input);
    for b in reader.by_ref().bytes() {
        let b = b?;
        if depth == 0 {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' => {}
                b'[' if !opened => opened = true,
                b'{' if opened && !ended && want => {
                    depth = 1;
                    row.push(b);
                    continue;
                }
                b',' if opened && !ended && !want => want = true,
                b']' if opened && !ended && !want => ended = true,
                _ => return Err("invalid catalogue array".into()),
            }
            out.write_all(&[b])?;
            continue;
        }
        if row.len() >= MIB {
            return Err("oversized catalogue row".into());
        }
        row.push(b);
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(i) = start {
            if b == b'\\' {
                escaped = true
            }
            if b == b'"' {
                let s: &[u8] = &row[i..];
                let text = serde_json::from_slice::<std::borrow::Cow<str>>(s)?;
                upload::reject_ocm(&text)?;
                if text.eq_ignore_ascii_case("ocm") {
                    return Err("OCM storage disabled".into());
                }
                start = None
            }
            continue;
        }
        match b {
            b'"' => start = Some(row.len() - 1),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    if let Some((key, signature)) = record(&row, feed)? {
                        identified |= signature;
                        ids.insert(key);
                    }
                    out.write_all(&row)?;
                    n += 1;
                    want = false;
                    row.clear();
                }
            }
            _ => {}
        }
    }
    if !identified || !ended || ids.is_empty() || ids.len() * 10 < n * 9 {
        return Err("incomplete or misrouted catalogue".into());
    }
    Ok(ids.len())
}

struct Lines<'a> {
    input: BufReader<&'a mut dyn Read>,
    out: &'a mut dyn Write,
    line: Vec<u8>,
    offset: usize,
    limit: usize,
    last: String,
}
impl<'a> Lines<'a> {
    fn new(input: &'a mut dyn Read, out: &'a mut dyn Write, limit: usize) -> Self {
        Self {
            input: BufReader::new(input),
            out,
            line: vec![],
            offset: 0,
            limit,
            last: String::new(),
        }
    }
    fn next(&mut self) -> Result<Option<&str>> {
        self.line.clear();
        let n = self
            .input
            .by_ref()
            .take(self.limit as u64 + 1)
            .read_until(b'\n', &mut self.line)?;
        if n == 0 {
            return Ok(None);
        }
        if n > self.limit {
            return Err("oversized archive line".into());
        }
        let text = std::str::from_utf8(&self.line)?
            .trim_start_matches('\u{feff}')
            .trim_end();
        upload::reject_ocm(text)?;
        if text.starts_with('<') || text.contains('\0') {
            return Err("invalid archive text".into());
        }
        if !text.is_empty() {
            self.last.clear();
            self.last.push_str(text);
        }
        self.out.write_all(&self.line)?;
        self.offset = 0;
        Ok(Some(text))
    }
}
impl Read for Lines<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.offset == self.line.len()
            && self
                .next()
                .map_err(|_| io::ErrorKind::InvalidData)?
                .is_none()
        {
            return Ok(0);
        }
        let size = buf.len().min(self.line.len() - self.offset);
        buf[..size].copy_from_slice(&self.line[self.offset..self.offset + size]);
        self.offset += size;
        Ok(size)
    }
}

fn observed(feed: Extra, lines: &mut Lines<'_>) -> Result<usize> {
    let n = crate::event_import::validate_observed(&mut *lines, feed == Extra::Eop)?;
    // The importer intentionally stops at END OBSERVED. Check and preserve the
    // remaining prediction blocks without adding them to the observation count.
    io::copy(&mut *lines, &mut io::sink())?;
    if !lines.last.starts_with("END ") {
        return Err("truncated environment archive".into());
    }
    Ok(n)
}

fn tle(feed: Extra, lines: &mut Lines<'_>) -> Result<usize> {
    pairs(feed, lines, |_, _| Ok(()))
}

pub(crate) fn visit_tle(
    feed: Extra,
    input: &mut dyn Read,
    visit: impl FnMut(&str, &str) -> Result<()>,
) -> Result<(usize, String)> {
    if !matches!(feed, Extra::Tle | Extra::Xp) {
        return Err("expected TLE archive".into());
    }
    let mut reader = Hashed {
        reader: input,
        hash: Sha256::new(),
    };
    let count = pairs(
        feed,
        &mut Lines::new(&mut reader, &mut io::sink(), 256),
        visit,
    )?;
    if count < 20000 {
        return Err("incomplete Spacebook TLE archive".into());
    }
    Ok((count, format!("{:x}", reader.hash.finalize())))
}

fn pairs(
    feed: Extra,
    lines: &mut Lines<'_>,
    mut visit: impl FnMut(&str, &str) -> Result<()>,
) -> Result<usize> {
    let mut ids = BTreeSet::new();
    let mut first = None;
    while let Some(line) = lines.next()? {
        if line.trim().is_empty() {
            continue;
        }
        if !line.is_ascii()
            || line.len() != 69
            || !line[2..7].trim().bytes().all(|b| b.is_ascii_alphanumeric())
            || line[2..7].trim().is_empty()
        {
            return Err("invalid element line".into());
        }
        let checksum = line.as_bytes()[..68]
            .iter()
            .map(|&b| match b {
                b'0'..=b'9' => u32::from(b - b'0'),
                b'-' => 1,
                _ => 0,
            })
            .sum::<u32>()
            % 10;
        if line.as_bytes()[68] != b'0' + checksum as u8 {
            return Err("invalid TLE checksum".into());
        }
        let id = &line[2..7];
        if line.starts_with("1 ") && first.is_none() {
            let expected = if feed == Extra::Xp { b'4' } else { b'0' };
            if line.as_bytes()[62] != expected {
                return Err("incorrect TLE model".into());
            }
            let d = crate::number(&line[20..32])?;
            if !(1.0..367.0).contains(&d) || !line[18..20].bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid element epoch".into());
            }
            first = Some(line.to_owned())
        } else if line.starts_with("2 ") && first.as_ref().is_some_and(|a| &a[2..7] == id) {
            if !(0.0..=180.).contains(&crate::number(line[8..16].trim())?)
                || crate::number(line[52..63].trim())? <= 0.
            {
                return Err("invalid element pair".into());
            }
            if !ids.insert(id.to_owned()) {
                return Err("duplicate element pair".into());
            }
            visit(&first.take().unwrap(), line)?;
        } else {
            return Err("unpaired element set".into());
        }
    }
    if first.is_some() {
        return Err("truncated element set".into());
    }
    Ok(ids.len())
}

fn csv(feed: Extra, lines: &mut Lines<'_>) -> Result<usize> {
    let mut csv = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(lines);
    let header = csv.headers()?;
    let key = header
        .iter()
        .position(|s| {
            let normalized = s.to_ascii_lowercase().replace([' ', '_', '-'], "");
            matches!(
                normalized.as_str(),
                "noradid" | "noradcatid" | "norad" | "noradnumber" | "noradcatalogid"
            )
        })
        .ok_or("missing NORAD column")?;
    if feed == Extra::CatalogueCsv
        && (!header.iter().any(|s| s == "OBJECT_NAME")
            || !header.iter().any(|s| s == "NORAD_CAT_ID"))
        || header.len() < 2
        || feed == Extra::DetailsCsv
            && (!header.iter().any(|s| s == "NORAD Id")
                || !header.iter().any(|s| s == "Space-Track Name"))
    {
        return Err("invalid CSV layout".into());
    }
    let mut ids = BTreeSet::new();
    for row in csv.records() {
        let row = row?;
        if row.as_slice().len() > MIB {
            return Err("oversized CSV record".into());
        }
        let n = row[key].parse::<u32>()?;
        if n == 0 || !ids.insert(n) {
            return Err("invalid or repeated CSV ID".into());
        }
    }
    Ok(ids.len())
}

pub(super) fn parse(feed: Extra, input: &mut dyn Read, output: &mut dyn Write) -> Result<Batch> {
    let mut reader = Hashed {
        reader: input,
        hash: Sha256::new(),
    };
    let (count, min) = match feed {
        Extra::Tle | Extra::Xp => (tle(feed, &mut Lines::new(&mut reader, output, 256))?, 20000),
        Extra::Details | Extra::Supplemental => (
            json(feed, &mut reader, output)?,
            if feed == Extra::Details { 60000 } else { 20000 },
        ),
        Extra::CatalogueCsv | Extra::DetailsCsv => {
            (csv(feed, &mut Lines::new(&mut reader, output, MIB))?, 60000)
        }
        Extra::Eop | Extra::Weather => (
            observed(feed, &mut Lines::new(&mut reader, output, 16384))?,
            20001,
        ),
    };
    if count < min {
        return Err("incomplete Spacebook archive".into());
    }
    Ok(Batch {
        count,
        digest: format!("{:x}", reader.hash.finalize()),
        payload: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inspect(feed: Extra, text: &str) -> Result<usize> {
        let mut output = vec![];
        let mut input = text.as_bytes();
        let n = match feed {
            Extra::Details | Extra::Supplemental => json(feed, &mut input, &mut output)?,
            Extra::Tle | Extra::Xp => tle(feed, &mut Lines::new(&mut input, &mut output, 256))?,
            Extra::Weather | Extra::Eop => {
                observed(feed, &mut Lines::new(&mut input, &mut output, 16384))?
            }
            _ => csv(feed, &mut Lines::new(&mut input, &mut output, MIB))?,
        };
        assert_eq!(output, text.as_bytes());
        Ok(n)
    }
    #[test]
    fn catalogue_keys_and_nested_fields() -> Result<()> {
        let details = r#"[ {"noradId":42,"discosMsg":{"a":"}","other":[{}]}} ]"#;
        let supplemental = r#"[{"id":"a-b","status":"Active"}]"#;
        assert_eq!(inspect(Extra::Details, details)?, 1);
        assert_eq!(inspect(Extra::Supplemental, supplemental)?, 1);
        assert!(inspect(Extra::Details, supplemental).is_err());
        for data in [
            details.replace("other", r#"CCSDS_\u004fCM_VERS"#),
            details.replace("other", "TRAJ_START"),
            details.replace(']', ""),
            details.replace("} ]", "}, ]"),
        ] {
            assert!(inspect(Extra::Details, &data).is_err());
        }
        Ok(())
    }
    #[test]
    fn column_layout_and_pair_matching() -> Result<()> {
        let text = "NORAD Id,Space-Track Name\r\n42,\"name, with comma\"\r\n";
        for f in [Extra::CatalogueCsv, Extra::DetailsCsv] {
            let text = if f == Extra::CatalogueCsv {
                "NORAD_CAT_ID,OBJECT_NAME\r\n42,name\r\n"
            } else {
                text
            };
            assert_eq!(inspect(f, text)?, 1);
            assert!(inspect(f, &text.replace("42", "CCSDS_OCM_VERS")).is_err());
            assert!(inspect(f, &text.replace("NORAD", "unknown")).is_err());
        }
        let body = "1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753\r\n2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667\r\n";
        assert!(inspect(Extra::Xp, body).is_err());
        let xp = body.replace("4 0  4753", "4 4  4757");
        assert!(inspect(Extra::Tle, &xp).is_err());
        for f in [Extra::Tle, Extra::Xp] {
            let body = if f == Extra::Xp { xp.as_str() } else { body };
            assert_eq!(inspect(f, body)?, 1);
            assert!(inspect(f, &body.repeat(2)).is_err());
            assert!(inspect(f, &body.replace("00000-0", "00001-0")).is_err());
            assert!(inspect(f, &body.replace("2 00005", "2 00006")).is_err());
            assert!(inspect(f, &body[..70]).is_err());
        }
        Ok(())
    }
    #[test]
    fn observation_boundaries_and_predictions() -> Result<()> {
        let header = "BEGIN OBSERVED\n";
        let tail = "\nEND OBSERVED\nBEGIN PREDICTED\nother\nEND PREDICTED\n";
        for (feed, row) in [
            (
                Extra::Eop,
                "2025 01 01 60676 0.1 0.2 0.3 -0.4 0.5 0.6 0.7 0.8 37",
            ),
            (
                Extra::Weather,
                "2025 01 01 1512 12 10 10 20 20 10 10 20 20 120 4 4 7 7 4 4 7 7 6 0.2 2 31 123.4 0 111.1 112.2 113.3 114.4 115.5",
            ),
        ] {
            let data = format!("{header}{row}{tail}");
            assert_eq!(inspect(feed, &data)?, 1);
            for invalid in [
                data.replace("END OBSERVED", ""),
                data.replace("END PREDICTED", ""),
                data.replace("other", "CCSDS_OCM_VERS"),
                data.replace("2025", "2025 xxx"),
            ] {
                assert!(inspect(feed, &invalid).is_err());
            }
        }
        Ok(())
    }
}
