//! Field order and measurement units are shared by every source projection.
use rusqlite::types::ValueRef;
use serde_json::{Value, json};
use spaceenv::flux::ActivityDate;

#[derive(Clone, Copy)]
pub(super) enum Rule {
    Text,
    Class,
    Date,
    Absolute(f64),
    Relative(f64),
}
use Rule::*;
pub(super) const N: usize = 26;
pub(super) const DECAY: usize = 6;
pub(super) const INCLINATION: usize = 7;
pub(super) const APOGEE: usize = 9;
pub(super) const PERIGEE: usize = 10;
pub(super) const MASS: usize = 12;
pub(super) const HBR: usize = 14;
pub(super) const FIELDS: [(&str, Rule); N] = [
    ("name", Text),
    ("cospar_id", Text),
    ("object_class", Class),
    ("country", Text),
    ("launch_site", Text),
    ("launch_date", Date),
    ("decay_date", Date),
    ("inclination_deg", Absolute(0.5)),
    ("period_min", Absolute(0.5)),
    ("apogee_km", Absolute(20.)),
    ("perigee_km", Absolute(20.)),
    ("rcs_size", Text),
    ("mass_kg", Relative(0.01)),
    ("dry_mass_kg", Relative(0.01)),
    ("hard_body_radius_m", Relative(0.01)),
    ("cross_section_m2", Relative(0.05)),
    ("span_m", Relative(0.05)),
    ("diameter_m", Relative(0.05)),
    ("length_m", Relative(0.05)),
    ("ballistic_coefficient", Relative(0.05)),
    ("shape", Text),
    ("manufacturer", Text),
    ("bus", Text),
    ("orbit_type", Text),
    ("motor", Text),
    ("owner", Text),
];
#[derive(Debug, Default, PartialEq)]
pub(super) enum Cell {
    #[default]
    Missing,
    Invalid,
    Number(f64),
    Label(String),
}
impl Cell {
    pub fn numeric(&self) -> Option<f64> {
        if let Self::Number(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn usable(&self) -> bool {
        matches!(self, Self::Label(_) | Self::Number(_))
    }
}
fn date(raw: &str) -> Option<String> {
    let iso = raw.as_bytes().get(4) == Some(&b'-');
    let (y, m, d) = if iso {
        if raw.as_bytes().get(7) != Some(&b'-') {
            return None;
        }
        (raw.get(..4)?, raw.get(5..7)?.parse().ok()?, raw.get(8..10)?)
    } else {
        let mut parts = raw.split_ascii_whitespace();
        let year = parts.next()?;
        let month = parts.next()?;
        let index = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ]
        .iter()
        .position(|m| m.eq_ignore_ascii_case(month))?;
        let day = parts.next()?.split(|c: char| !c.is_ascii_digit()).next()?;
        (year, (index + 1) as u8, day)
    };
    if y.len() != 4
        || d.is_empty()
        || d.len() > 2
        || !y.bytes().chain(d.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let day = d.parse().ok()?;
    ActivityDate::new(y.parse().ok()?, m, day).ok()?;
    Some(format!("{y}-{m:02}-{day:02}"))
}
fn normalized(raw: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ')
            }
            out.extend(ch.to_lowercase());
            space = false;
        } else if ch.is_whitespace() || matches!(ch, '-' | '_') {
            space = true
        }
    }
    out
}
impl Rule {
    pub fn describe(self) -> Value {
        match self {
            Text => json!("normalized_text"),
            Class => json!("catalogue_class"),
            Date => json!("calendar_day"),
            Absolute(v) => json!({"absolute":v}),
            Relative(v) => json!({"relative":v}),
        }
    }
    pub fn parse(self, index: usize, raw: ValueRef<'_>) -> Cell {
        let text = match raw {
            ValueRef::Null => return Cell::Missing,
            ValueRef::Text(v) => match std::str::from_utf8(v) {
                Ok(t) => t.trim(),
                Err(_) => return Cell::Invalid,
            },
            _ => "",
        };
        if matches!(raw, ValueRef::Text(_)) && text.is_empty() {
            return Cell::Missing;
        }
        match self {
            Absolute(_) | Relative(_) => {
                let n = match raw {
                    ValueRef::Integer(v) => v as f64,
                    ValueRef::Real(v) => v,
                    _ => match text.parse() {
                        Ok(v) => v,
                        Err(_) => return Cell::Invalid,
                    },
                };
                if !n.is_finite()
                    || n < 0.
                    || n == 0. && !matches!(index, INCLINATION | PERIGEE)
                    || index == INCLINATION && n > 180.
                {
                    Cell::Invalid
                } else {
                    Cell::Number(n)
                }
            }
            Date => date(text).map_or(Cell::Invalid, Cell::Label),
            Text | Class => {
                let mut label = normalized(text);
                if matches!(self, Class) {
                    label = match label.as_str() {
                        "pay" => "payload".into(),
                        "deb" => "debris".into(),
                        "rb" => "rocket body".into(),
                        _ => label,
                    }
                }
                if label.is_empty() {
                    Cell::Invalid
                } else {
                    Cell::Label(label)
                }
            }
        }
    }
    pub fn agrees(self, a: &Cell, b: &Cell) -> bool {
        match (self, a, b) {
            (Absolute(t), Cell::Number(x), Cell::Number(y)) => (x - y).abs() <= t,
            (Relative(t), Cell::Number(x), Cell::Number(y)) => (x - y).abs() / x.max(*y) <= t,
            (_, Cell::Label(x), Cell::Label(y)) => x == y,
            _ => false,
        }
    }
}
