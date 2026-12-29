//! Alternate OMM encodings from the same provider.
//! Do not overwrite the propagation table produced by the JSON endpoint.
use super::{Batch, Source, upload};
use crate::{Result, public::Hashed};
use quick_xml::events::Event;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{self, BufRead, BufReader, Read, Write},
};

const MAX: usize = 65536;
fn insert(ids: &mut BTreeSet<u32>, text: &str) -> Result<()> {
    let n = text.trim().parse::<u32>()?;
    if !(1..=999999999).contains(&n) || ids.len() >= 120000 || !ids.insert(n) {
        return Err("invalid or repeated NORAD identifier".into());
    }
    Ok(())
}

fn kvn(input: &mut dyn Read, out: &mut dyn Write) -> Result<BTreeSet<u32>> {
    let mut reader = BufReader::new(input);
    let mut line = Vec::new();
    let mut ids = BTreeSet::new();
    let mut count = 0;
    let mut epoch = false;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(MAX as u64 + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() > MAX {
            return Err("oversized KVN line".into());
        }
        let text = std::str::from_utf8(&line)?
            .trim_start_matches('\u{feff}')
            .trim();
        upload::reject_ocm(text)?;
        if !text.is_empty()
            && !text.starts_with("COMMENT")
            && !matches!(
                text,
                "META_START" | "META_STOP" | "DATA_START" | "DATA_STOP"
            )
        {
            let (k, v) = text.split_once('=').ok_or("invalid KVN field")?;
            match k.trim() {
                "CCSDS_OMM_VERS" => {
                    if v.trim() != "3.0" || count != ids.len() || count > 0 && !epoch {
                        return Err("incomplete OMM KVN".into());
                    }
                    count += 1;
                    epoch = false;
                }
                _ if count == 0 => return Err("invalid KVN header".into()),
                "NORAD_CAT_ID" if count == ids.len() => {
                    return Err("multiple KVN identifiers".into());
                }
                "NORAD_CAT_ID" => insert(&mut ids, v)?,
                "EPOCH" if epoch => return Err("duplicate KVN epoch".into()),
                "EPOCH" => {
                    crate::utc::timestamp(v.trim())?;
                    epoch = true
                }
                _ => {}
            }
        }
        out.write_all(&line)?;
    }
    if count != ids.len() || !epoch {
        return Err("incomplete KVN".into());
    }
    Ok(ids)
}

// Record exactly what the XML tokenizer consumed, including whitespace.
// Never write an unchecked XML token or allow an unbounded event buffer.
struct Record<'a> {
    inner: BufReader<&'a mut dyn Read>,
    raw: Vec<u8>,
}
impl Read for Record<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(b)?;
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Record<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let remaining = MAX - self.raw.len();
        if remaining == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = self.inner.fill_buf()?;
        Ok(&bytes[..bytes.len().min(remaining)])
    }
    fn consume(&mut self, n: usize) {
        self.raw.extend_from_slice(&self.inner.buffer()[..n]);
        self.inner.consume(n);
    }
}

fn xml(input: &mut dyn Read, out: &mut dyn Write) -> Result<BTreeSet<u32>> {
    let mut reader = quick_xml::Reader::from_reader(Record {
        inner: BufReader::new(input),
        raw: vec![],
    });
    let mut ids = BTreeSet::new();
    let mut buf = vec![];
    let mut depth = 0usize;
    let mut root = false;
    let mut record = None;
    let mut records = 0;
    let mut field = None;
    let mut epochs = 0;
    loop {
        buf.clear();
        let mut done = false;
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let name = e.local_name();
                let name = name.as_ref();
                if depth == 0 {
                    if root
                        || !(name.eq_ignore_ascii_case(b"ndm") || name.eq_ignore_ascii_case(b"omm"))
                    {
                        return Err("invalid OMM root".into());
                    }
                    root = true;
                }
                if depth >= 32 || name.eq_ignore_ascii_case(b"ocm") || field.is_some() {
                    return Err("invalid XML structure".into());
                }
                if name.eq_ignore_ascii_case(b"omm") {
                    if record.is_some() {
                        return Err("nested OMM".into());
                    }
                    record = Some(depth);
                    records += 1;
                }
                if matches!(name, b"NORAD_CAT_ID" | b"EPOCH") && record.is_none() {
                    return Err("field outside OMM".into());
                }
                if name == b"NORAD_CAT_ID" {
                    field = Some(true)
                }
                if name == b"EPOCH" {
                    field = Some(false)
                }
                depth += 1;
            }
            Event::End(_) => {
                if field.is_some() {
                    return Err("missing OMM field".into());
                }
                depth = depth.checked_sub(1).ok_or("unbalanced XML")?;
                if record == Some(depth) {
                    if ids.len() != records || epochs != records {
                        return Err("incomplete OMM record".into());
                    }
                    record = None;
                }
            }
            Event::Text(e) => {
                let text = std::str::from_utf8(e.as_ref())?.trim();
                if depth == 0 && !text.is_empty() {
                    return Err("unexpected XML text".into());
                }
                if let Some(is_id) = field.take() {
                    if is_id {
                        insert(&mut ids, text)?
                    } else {
                        crate::utc::timestamp(text)?;
                        epochs += 1
                    }
                }
            }
            Event::Empty(e)
                if depth > 0 && !e.local_name().as_ref().eq_ignore_ascii_case(b"ocm") => {}
            Event::Decl(_) if !root => {}
            Event::GeneralRef(e)
                if matches!(e.as_ref(), b"amp" | b"quot" | b"apos" | b"lt" | b"gt") => {}
            Event::Comment(_) => {}
            Event::Eof => done = true,
            _ => return Err("unsupported XML token".into()),
        }
        let raw = &mut reader.get_mut().raw;
        upload::reject_ocm(std::str::from_utf8(raw)?)?;
        out.write_all(raw)?;
        raw.clear();
        if done {
            break;
        }
    }
    if !root || records == 0 || depth != 0 || ids.len() != epochs {
        return Err("incomplete OMM XML".into());
    }
    Ok(ids)
}

pub(super) fn parse(source: Source, input: &mut dyn Read, output: &mut dyn Write) -> Result<Batch> {
    Ok(inspect(source, input, output)?.0)
}

pub(in crate::public) fn inspect(
    source: Source,
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> Result<(Batch, BTreeSet<u32>)> {
    let mut reader = Hashed {
        reader: input,
        hash: Sha256::new(),
    };
    let ids = match source {
        Source::BookKvn => kvn(&mut reader, output)?,
        Source::BookXml => xml(&mut reader, output)?,
        _ => return Err("unexpected encoding".into()),
    };
    let count = ids.len();
    if count < Source::BookOmm.min_rows() {
        return Err("too few OMM records".into());
    }
    Ok((
        Batch {
            count,
            digest: format!("{:x}", reader.hash.finalize()),
            payload: None,
        },
        ids,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    const XML: &str = r#"<?xml version="1.0"?>
<ndm><omm version="3.0"><body><NORAD_CAT_ID>42</NORAD_CAT_ID><EPOCH>2026-12-22T13:14:15Z</EPOCH></body></omm></ndm>
"#;
    const KVN: &str =
        "CCSDS_OMM_VERS = 3.0\r\nEPOCH = 2026-12-22T13:14:15Z\r\nNORAD_CAT_ID = 42\r\n";
    #[test]
    fn keeps_exact_encodings_and_rejects_partial_or_foreign_bodies() -> Result<()> {
        let mut out = vec![];
        assert_eq!(xml(&mut XML.as_bytes(), &mut out)?.len(), 1);
        assert_eq!(out, XML.as_bytes());
        out.clear();
        assert_eq!(kvn(&mut KVN.as_bytes(), &mut out)?.len(), 1);
        assert_eq!(out, KVN.as_bytes());
        let sections =
            KVN.replace("EPOCH", "META_START\nMETA_STOP\nEPOCH") + "DATA_START\nDATA_STOP\n";
        assert_eq!(kvn(&mut sections.as_bytes(), &mut io::sink())?.len(), 1);
        for bad in [
            XML.replace("</omm>", ""),
            XML.replace("<body>", "<ocm>"),
            XML.replace("42", "0"),
            XML.repeat(2),
            XML.replace("<EPOCH>", "</body></omm><omm><body><EPOCH>"),
            XML.replace("42", "1000000000"),
            "<html/>".into(),
            "<ndm><omm><!DOCTYPE x></omm></ndm>".into(),
        ] {
            assert!(xml(&mut bad.as_bytes(), &mut io::sink()).is_err())
        }
        for bad in [
            KVN.repeat(2),
            KVN.to_owned() + "EPOCH = 2026-01-02T00:00:00Z\n",
            KVN.replace("OMM", "OCM"),
            KVN.replace("EPOCH", "TRAJ_REF_FRAME"),
            KVN.replace("42", "0"),
            KVN.replace("EPOCH", "OTHER"),
        ] {
            assert!(kvn(&mut bad.as_bytes(), &mut io::sink()).is_err())
        }
        Ok(())
    }
}
