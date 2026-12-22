//! Bounded offline JSON rows, optionally wrapped in a complete JSON:API document.
use crate::Result;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{
    fmt,
    io::{BufReader, Read},
};

// A malformed single element must not allocate an entire capture before validation.
// Allow one buffer of read-ahead, then check the exact element length below.
struct Limited<'a, R>(R, &'a std::cell::Cell<usize>);
impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.get() > MAX_ROW + 65536 {
            return Err(std::io::Error::other("oversized record"));
        }
        let n = self.0.read(buf)?;
        self.1.set(self.1.get() + n);
        Ok(n)
    }
}
const MAX_ROW: usize = 1024 * 1024;

pub(crate) enum Shape {
    Array,
    Document,
    Either,
}
struct Rows<'a> {
    bytes: &'a std::cell::Cell<usize>,
    insert: &'a mut dyn FnMut(Value) -> Result<()>,
}
impl<'de> DeserializeSeed<'de> for &mut Rows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> std::result::Result<(), D::Error> {
        de.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for &mut Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("archive rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while let Some(raw) = seq.next_element::<Box<serde_json::value::RawValue>>()? {
            if raw.get().len() > MAX_ROW {
                return Err(Error::custom("oversized row"));
            }
            self.bytes.set(0);
            let row = serde_json::from_str(raw.get()).map_err(|_| Error::custom("invalid row"))?;
            (self.insert)(row).map_err(|_| Error::custom("invalid archive row"))?;
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut found = false;
        while let Some(k) = map.next_key::<String>()? {
            if k == "data" {
                if found {
                    return Err(Error::custom("duplicate data"));
                }
                map.next_value_seed(&mut *self)?;
                found = true;
            } else if k == "links" {
                let links = map.next_value::<Value>()?;
                if !links["next"].is_null() {
                    return Err(Error::custom("incomplete DISCOS page"));
                }
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if !found {
            return Err(Error::custom("missing data"));
        }
        Ok(())
    }
}

pub(crate) fn read(
    file: impl Read,
    shape: Shape,
    mut insert: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    let bytes = std::cell::Cell::new(0);
    let mut rows = Rows {
        bytes: &bytes,
        insert: &mut insert,
    };
    let mut de = serde_json::Deserializer::from_reader(BufReader::with_capacity(
        65536,
        Limited(file, &bytes),
    ));
    let parsed = match shape {
        Shape::Document => de.deserialize_map(&mut rows),
        Shape::Either => de.deserialize_any(&mut rows),
        Shape::Array => de.deserialize_seq(&mut rows),
    };
    parsed
        .and_then(|_| de.end())
        .map_err(|e| format!("invalid capture at line {} column {}", e.line(), e.column()))?;

    Ok(())
}
