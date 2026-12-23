//! Describe evidence without altering choices or eligibility.
use super::Object;

/// One pair of eligible values from distinct providers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Agreement {
    Identical,
    Classified(Difference),
}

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
    /// Calendar day of the selected launch date, using its source format.
    pub fn launch_day(&self) -> Option<(u32, u32, u32)> {
        let row = self
            .records
            .get(self.fields.get("launch_date")?.selected?)?;
        day(row.table, row.get("launch_date")?)
    }

    // Identify exactly two complete eligible rows. An independent diameter
    // (for example DISCOS) is still evidence, but cannot define both axes.
    fn crossed_rows(&self) -> Option<[usize; 2]> {
        let length = self.fields.get("length_m")?;
        let diameter = self.fields.get("diameter_m")?;
        if !length.differs || !diameter.differs {
            return None;
        }
        let mut complete = length.candidates.iter().filter(|c| {
            c.excluded.is_none()
                && diameter
                    .candidates
                    .iter()
                    .any(|d| d.record == c.record && d.excluded.is_none())
        });
        let a = complete.next()?.record;
        let b = complete.next()?.record;
        if complete.next().is_some() {
            return None;
        }
        let pair = |i: usize| {
            let r = self.records.get(i)?;
            Some((decimal(r.get("length_m")?)?, decimal(r.get("diameter_m")?)?))
        };
        let (l, d) = pair(a)?;
        let (other_l, other_d) = pair(b)?;
        (l != d && l == other_d && d == other_l).then_some([a, b])
    }

    pub(super) fn keep_dimension_pair(&mut self) {
        let Some(pair) = self.crossed_rows() else {
            return;
        };
        let length = &self.fields["length_m"];
        let diameter = &self.fields["diameter_m"];
        if length.manual && diameter.manual {
            return;
        }
        let anchor = if diameter.manual {
            diameter.selected
        } else {
            length.selected
        };
        if let Some(i) = anchor.filter(|i| pair.contains(i)) {
            for key in ["length_m", "diameter_m"] {
                if let Some(field) = self.fields.get_mut(key) {
                    field.selected = Some(i);
                }
            }
        }
    }

    /// None means no eligible text difference, including absent or excluded-only fields.
    /// Calendar agreement says nothing about the precise instant of an event.
    pub fn difference(&self, key: &str) -> Option<Difference> {
        let field = self.fields.get(key)?;
        if !field.differs {
            return None;
        }
        let inputs = field
            .candidates
            .iter()
            .filter(|c| c.excluded.is_none())
            .map(|c| &self.records[c.record]);
        Some(self.classify(key, inputs, None))
    }

    /// Compare indices in this field's candidates. Invalid, excluded and
    /// same-provider pairs supply no independent evidence.
    pub fn agreement(&self, key: &str, left: usize, right: usize) -> Option<Agreement> {
        let field = self.fields.get(key)?;
        let eligible = |index: usize| {
            field
                .candidates
                .get(index)
                .filter(|c| c.excluded.is_none())
                .map(|c| c.record)
        };
        let indices = [eligible(left)?, eligible(right)?];
        let a = self.records.get(indices[0])?;
        let b = self.records.get(indices[1])?;
        if a.provider() == b.provider() {
            return None;
        }
        Some(if a.get(key)? == b.get(key)? {
            Agreement::Identical
        } else {
            Agreement::Classified(self.classify(key, [a, b].into_iter(), Some(indices)))
        })
    }

    fn classify<'a>(
        &self,
        key: &str,
        inputs: impl Iterator<Item = &'a super::Record>,
        pair: Option<[usize; 2]>,
    ) -> Difference {
        use Difference::*;
        match key {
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
            "length_m" | "diameter_m"
                if self.crossed_rows().is_some_and(|rows| {
                    pair.is_none_or(|p| p.iter().all(|i| rows.contains(i)))
                }) =>
            {
                CheckDimensions
            }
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
        }
    }
}
#[cfg(test)]
mod tests;
