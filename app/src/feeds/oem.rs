//! Bounded OEM export from one original trajectory. No companion lookup or storage.
use super::{MAX_POINTS, Result, parse};
use crate::{
    covariance::{self, Matrix, PositionFrame},
    frames::Orientation,
    number, store,
    utc::timestamp,
};
use rusqlite::Connection;
use std::fmt::Write;

#[cfg(test)]
mod tests;

struct Block {
    ms: i64,
    frame: String,
    c: Matrix<6>,
}
impl Block {
    fn new(ms: i64, frame: &str, ltm: &[f64]) -> Result<Self> {
        if ltm.len() != 21 || frame.len() > 16 {
            return Err("invalid covariance block".into());
        }
        let c = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let n = i.max(j);
                ltm[n * (n + 1) / 2 + i.min(j)]
            })
        });
        Ok(Self {
            ms,
            frame: frame.into(),
            c,
        })
    }
}

// Accept our compact epoch rows as well as EPOCH = ... followed by six LTM rows.
// OEM covariance remains export-only; screening still ignores OEM uncertainty.
fn oem_blocks(raw: &str) -> Result<Vec<Block>> {
    let mut out = vec![];
    let mut inside = false;
    let mut frame = None;
    let mut epoch = None;
    let mut values = Vec::with_capacity(21);
    let mut row = 1;
    for line in raw.lines().map(str::trim) {
        if line == "COVARIANCE_START" {
            if inside {
                return Err("nested covariance section".into());
            }
            inside = true;
            frame = None;
            continue;
        }
        if !inside || line.is_empty() || line.starts_with("COMMENT") {
            continue;
        }
        if line == "COVARIANCE_STOP" {
            if epoch.is_some() {
                return Err("incomplete covariance".into());
            }
            inside = false;
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let v = value.trim();
            match key.trim() {
                "COV_REF_FRAME" if row == 1 => frame = Some(v),
                "COV_ORDERING" if v == "LTM" => (),
                "EPOCH" if epoch.is_none() => epoch = Some(timestamp(v)?.1),
                _ => return Err("unsupported OEM covariance metadata".into()),
            }
        } else if let Some(ms) = epoch {
            for token in line.split_ascii_whitespace().take(7) {
                values.push(number(token)?);
            }
            if values.len() != row * (row + 1) / 2 {
                return Err("invalid covariance row".into());
            }
            row += 1;
            if row == 7 {
                if out.len() >= MAX_POINTS {
                    return Err("too many matrices".into());
                }
                out.push(Block::new(
                    ms,
                    frame.ok_or("missing covariance frame")?,
                    &values,
                )?);
                values.clear();
                epoch = None;
                row = 1;
            }
        } else {
            epoch = Some(timestamp(line)?.1);
        }
    }
    if inside {
        return Err("unterminated covariance".into());
    }
    Ok(out)
}

pub(crate) struct Export {
    pub body: String,
    pub omitted: usize,
    pub used_eop: bool,
}

pub(crate) fn render(
    db: &Connection,
    format: &str,
    raw: &str,
    name: &str,
    fixed: bool,
) -> Result<Export> {
    let mut blocks = if format == "oem" {
        oem_blocks(raw)?
    } else {
        vec![]
    };
    let (states, used) = parse::decode_collect(db, format, raw, false, &mut |ms, frame, v| {
        blocks.push(Block::new(ms, frame, v)?);
        Ok(())
    })?;
    if blocks.windows(2).any(|w| w[0].ms >= w[1].ms) {
        return Err("unordered covariance epochs".into());
    }
    let label = if fixed { "ITRF" } else { "EME2000" };
    let metadata = |key: &str| {
        raw.lines()
            .take(80)
            .filter_map(|line| line.split_once('='))
            .find_map(|(k, v)| (k.trim() == key && !v.trim().is_empty()).then(|| v.trim()))
    };
    let fallback = if name.is_empty() { "UNKNOWN" } else { name };
    let name = metadata("OBJECT_NAME").unwrap_or(fallback);
    let object = metadata("OBJECT_ID").unwrap_or(name);
    if [name, object]
        .iter()
        .any(|v| v.len() > 256 || v.chars().any(char::is_control))
    {
        return Err("invalid object name".into());
    }
    let mut stmt = db.prepare("SELECT strftime('%Y-%m-%dT%H:%M:%f',?1/1000.0,'unixepoch')")?;
    let mut time = |ms: i64| stmt.query_row([ms], |r| r.get::<_, String>(0));
    let now = time(store::now_ms()?)?;
    let start = time(states[0].epoch_ms)?;
    let end = time(states.last().unwrap().epoch_ms)?;
    let mut body = format!(
        "CCSDS_OEM_VERS = 2.0\nCREATION_DATE = {now}\nORIGINATOR = SPACE SAFETY\n\nMETA_START\n\
        OBJECT_NAME = {name}\nOBJECT_ID = {object}\nCENTER_NAME = EARTH\nREF_FRAME = {label}\nTIME_SYSTEM = UTC\n\
        START_TIME = {start}\nUSEABLE_START_TIME = {start}\nUSEABLE_STOP_TIME = {end}\nSTOP_TIME = {end}\n\
        INTERPOLATION = HERMITE\nINTERPOLATION_DEGREE = 7\nMETA_STOP\n\n"
    );
    let mut cov = String::new();
    let mut orientation = Orientation::default();
    let mut index = 0;
    let mut omitted = 0;
    let mut used_eop = used || fixed;
    for s in states {
        let ms = s.epoch_ms;
        let date = time(ms)?;
        let transform = if fixed {
            Some(orientation.at(db, ms)?)
        } else {
            None
        };
        let state = if let Some(t) = &transform {
            t.terrestrial(s.state)?
        } else {
            s.state
        };
        write!(body, "{date}")?;
        for x in state.r.into_iter().chain(state.v) {
            write!(body, " {x:.12e}")?;
        }
        body.push('\n');
        let Some(block) = blocks.get(index) else {
            continue;
        };
        if block.ms != ms {
            continue;
        }
        index += 1;
        let mut c = covariance::positive(&block.c).then_some(block.c);
        if parse::terrestrial(&block.frame) {
            used_eop = true;
            if !fixed {
                let axes = orientation.at(db, ms)?.axes(false);
                c = c.and_then(|m| covariance::rotate_cartesian(axes, m));
            }
        } else {
            if parse::basis(&block.frame)? == PositionFrame::Rtn {
                let axes = covariance::rtn_axes(s.state)?;
                c = c.and_then(|m| covariance::rotate_cartesian(axes, m));
            }
            if let Some(t) = &transform {
                c = c.and_then(|m| covariance::rotate_cartesian(t.axes(true), m));
            }
        }
        let Some(c) = c else {
            omitted += 1;
            continue;
        };
        if cov.is_empty() {
            writeln!(
                cov,
                "\nCOVARIANCE_START\nCOV_REF_FRAME = {label}\nCOV_ORDERING = LTM"
            )?;
        }
        writeln!(cov, "{date}")?;
        for (i, row) in c.iter().enumerate() {
            for (j, x) in row[..=i].iter().enumerate() {
                if j > 0 {
                    cov.push(' ');
                }
                write!(cov, "{x:.12e}")?;
            }
            cov.push('\n');
        }
    }
    if index != blocks.len() {
        return Err("covariance epoch has no exact trajectory state".into());
    }
    if !cov.is_empty() {
        body.push_str(&cov);
        body.push_str("COVARIANCE_STOP\n");
    }
    Ok(Export {
        body,
        omitted,
        used_eop,
    })
}
