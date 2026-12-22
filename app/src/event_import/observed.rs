//! Spacebook CelesTrak-format fixed-column archives. Never publish predictions.
use super::{Feed, Result};
use rusqlite::{Statement, params};
use std::io::{BufRead, BufReader, Read};

pub(super) fn read(file: impl Read, feed: Feed, stmt: &mut Statement) -> Result<()> {
    scan(file, feed, Some(stmt)).map(|_| ())
}
pub(super) fn scan(file: impl Read, feed: Feed, mut stmt: Option<&mut Statement>) -> Result<usize> {
    let mut count = 0;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut active = false;
    let mut previous = None;
    loop {
        line.clear();
        let n = reader.by_ref().take(16385).read_line(&mut line)?;
        if n == 0 || n > 16384 {
            return Err("missing observed boundaries or long line".into());
        }
        let s = line.trim();
        if !active {
            active = s == "BEGIN OBSERVED";
            continue;
        }
        if s == "END OBSERVED" {
            break;
        }
        if s.is_empty() {
            continue;
        }
        let a = s.split_ascii_whitespace().collect::<Vec<_>>();
        if a.len() != if feed == Feed::Eop { 13 } else { 33 } {
            return Err("wrong observed column count".into());
        }
        let int = |i: usize| a[i].parse::<i64>();
        let real = |i: usize| crate::number(a[i]);
        let day = format!("{:04}-{:02}-{:02}", int(0)?, int(1)?, int(2)?);
        let ms = crate::utc::timestamp(&format!("{day}T00:00:00Z"))?.1;
        if previous.is_some_and(|p| p >= ms) {
            return Err("out-of-order observations".into());
        }
        previous = Some(ms);
        if feed == Feed::Eop {
            let mjd = int(3)?;
            if mjd != ms.div_euclid(86400000) + 40587 {
                return Err("inconsistent MJD".into());
            }
            let values = params![
                mjd,
                real(4)?,
                real(5)?,
                real(6)?,
                real(7)?,
                real(8)?,
                real(9)?,
                real(10)?,
                real(11)?,
                int(12)?
            ];
            if let Some(q) = stmt.as_deref_mut() {
                q.execute(values)?;
            }
        } else {
            let kp = (5..13)
                .map(int)
                .collect::<std::result::Result<Vec<_>, _>>()?;
            for i in 14..22 {
                int(i)?;
            }
            int(27)?;
            for i in [28, 29, 32] {
                real(i)?;
            }
            let values = params![
                day,
                int(3)?,
                int(4)?,
                int(13)?,
                int(22)?,
                real(23)?,
                int(24)?,
                int(25)?,
                real(26)?,
                real(30)?,
                real(31)?,
                serde_json::to_string(&kp)?
            ];
            if let Some(q) = stmt.as_deref_mut() {
                q.execute(values)?;
            }
        }
        count += 1;
    }
    Ok(count)
}
