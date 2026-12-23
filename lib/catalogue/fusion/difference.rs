//! Describe evidence without altering choices or eligibility.
use super::Object;

/// Classification of a raw text difference among eligible candidates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Difference {
    SameDay,
    SameNumber,
    CheckDimensions,
    CheckCodes,
    UnknownEpoch,
    Unparsed,
    DifferentValue,
}
impl Difference {
    pub fn code(self) -> &'static str {
        match self {
            Self::SameDay => "same_day",
            Self::SameNumber => "same_number",
            Self::CheckDimensions => "check_dimensions",
            Self::CheckCodes => "check_codes",
            Self::UnknownEpoch => "unknown_epoch",
            Self::Unparsed => "unparsed",
            Self::DifferentValue => "different_value",
        }
    }
    pub fn needs_review(self) -> bool {
        !matches!(self, Self::SameDay | Self::SameNumber)
    }
}

// A coefficient and decimal exponent avoid float rounding and tolerance guesses.
#[derive(Eq, PartialEq)]
struct Decimal(bool, String, i32);
fn decimal(s: &str) -> Option<Decimal> {
    if s.len() > 128 {
        return None;
    }
    let (mantissa, power) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (s, 0),
    };
    let m = mantissa.strip_prefix(['-', '+']).unwrap_or(mantissa);
    let (a, b) = m.split_once('.').unwrap_or((m, ""));
    if a.is_empty() && b.is_empty() || !a.bytes().chain(b.bytes()).all(|x| x.is_ascii_digit()) {
        return None;
    }
    let digits = format!("{a}{b}");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return Some(Decimal(false, "0".into(), 0));
    }
    let coefficient = significant.trim_end_matches('0');
    let exponent = power
        .checked_sub(b.len() as i32)?
        .checked_add((significant.len() - coefficient.len()) as i32)?;
    Some(Decimal(
        mantissa.starts_with('-'),
        coefficient.into(),
        exponent,
    ))
}
fn digits(s: &str, min: usize, max: usize) -> Option<u32> {
    if !(min..=max).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
fn day(table: &str, raw: &str) -> Option<(u32, u32, u32)> {
    let (y, m, d) = if table == "sb_reference" && raw.contains('/') {
        let mut tokens = raw.split_whitespace();
        let mut parts = tokens.next()?.split('/');
        let month = digits(parts.next()?, 1, 2)?;
        let date = digits(parts.next()?, 1, 2)?;
        let year = digits(parts.next()?, 4, 4)?;
        if parts.next().is_some() || !tokens.eq(["12:00:00", "AM"]) {
            return None;
        }
        (year, month, date)
    } else {
        let mut parts = raw.get(..10)?.split('-');
        let y = digits(parts.next()?, 4, 4)?;
        let m = digits(parts.next()?, 2, 2)?;
        let d = digits(parts.next()?, 2, 2)?;
        if raw.len() > 10 {
            let time = raw.get(10..)?.strip_prefix('T')?.strip_suffix('Z')?;
            let clock = if let Some((clock, fraction)) = time.split_once('.') {
                digits(fraction, 1, 9)?;
                clock
            } else {
                time
            };
            let mut t = clock.split(':');
            if digits(t.next()?, 2, 2)? > 23
                || digits(t.next()?, 2, 2)? > 59
                || digits(t.next()?, 2, 2)? > 59
                || t.next().is_some()
            {
                return None;
            }
        }
        (y, m, d)
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let limit = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (y > 0 && (1..=limit).contains(&d)).then_some((y, m, d))
}
impl Object {
    fn dimensions_cross(&self) -> bool {
        let pair = |key: &str| {
            let mut candidates = self
                .fields
                .get(key)?
                .candidates
                .iter()
                .filter(|c| c.excluded.is_none());
            let mut next = || {
                let i = candidates.next()?.record;
                Some((i, decimal(self.records.get(i)?.get(key)?)?))
            };
            let mut pair = [next()?, next()?];
            if candidates.next().is_some() {
                return None;
            }
            pair.sort_by_key(|x| x.0);
            Some(pair)
        };
        let (Some([a, b]), Some([c, d])) = (pair("length_m"), pair("diameter_m")) else {
            return false;
        };
        a.0 == c.0 && b.0 == d.0 && a.1 != b.1 && a.1 == d.1 && b.1 == c.1
    }

    /// None means no eligible text difference, including absent or excluded-only fields.
    /// Calendar agreement says nothing about the precise instant of an event.
    pub fn difference(&self, key: &str) -> Option<Difference> {
        use Difference::*;
        let field = self.fields.get(key)?;
        if !field.differs {
            return None;
        }
        let inputs = field
            .candidates
            .iter()
            .filter(|c| c.excluded.is_none())
            .map(|c| &self.records[c.record]);
        let result = match key {
            "launch_date" | "decay_date" => {
                let dates = inputs
                    .map(|r| day(r.table, r.get(key)?))
                    .collect::<Option<Vec<_>>>();
                match dates {
                    None => Unparsed,
                    Some(v) if v.windows(2).all(|w| w[0] == w[1]) => SameDay,
                    _ => DifferentValue,
                }
            }
            "country" | "launch_site" | "object_type" | "rcs_size" | "orbit_type" => CheckCodes,
            "length_m" | "diameter_m" if self.dimensions_cross() => CheckDimensions,
            _ if ["_kg", "_m", "_m2", "_km", "_min", "_deg"]
                .iter()
                .any(|suffix| key.ends_with(suffix)) =>
            {
                let values = inputs
                    .map(|r| decimal(r.get(key)?))
                    .collect::<Option<Vec<_>>>();
                match values {
                    None => Unparsed,
                    Some(v) if v.windows(2).all(|w| w[0] == w[1]) => SameNumber,
                    _ if matches!(
                        key,
                        "inclination_deg" | "period_min" | "perigee_km" | "apogee_km"
                    ) =>
                    {
                        UnknownEpoch
                    }
                    _ => DifferentValue,
                }
            }
            _ => DifferentValue,
        };
        Some(result)
    }
}
#[cfg(test)]
mod tests;
