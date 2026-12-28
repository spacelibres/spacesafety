use crate::Result;
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Record {
    pub norad_id: u32,
    pub cospar_id: Option<String>,
    name: Option<String>,
    alt_name: Option<String>,
    mass_raw: Option<String>,
    adcs: Option<String>,
    equipment: Option<String>,
    launch_pad: Option<String>,
    mission: Option<String>,
    payload: Option<String>,
    stable_date: Option<String>,
    status: Option<String>,
    transmitter_frequencies: Option<String>,
    vmag: Option<f64>,
    #[serde(rename = "type")]
    kind: Option<i64>,
    launch_date: Option<String>,
    country: Option<String>,
    owner: Option<String>,
    launch_site: Option<String>,
    launch_vehicle: Option<String>,
    manufacturer: Option<String>,
    bus: Option<String>,
    configuration: Option<String>,
    shape: Option<String>,
    launch_mass_kg: Option<f64>,
    dry_mass_kg: Option<f64>,
    length_m: Option<f64>,
    diameter_m: Option<f64>,
    span_m: Option<f64>,
    motor: Option<String>,
    rcs_m2: Option<f64>,
    purpose: Option<String>,
    source: Option<String>,
    source_urls: Vec<String>,
    tle_epoch: Option<String>,
    pub(super) tle_epoch_status: &'static str,
    tle1: Option<String>,
    tle2: Option<String>,
}
fn urls(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(a) => {
            for item in a {
                urls(item, out)
            }
        }
        Value::String(s) => {
            for token in s.split(|c: char| c.is_whitespace() || "[]\"',".contains(c)) {
                if (token.starts_with("https://") || token.starts_with("http://"))
                    && !out.iter().any(|v| v == token)
                {
                    out.push(token.to_owned());
                }
            }
        }
        _ => {}
    }
}
// Space-Track Alpha-5 uses a five-character field and omits I and O.
fn catalogue_number(field: &str) -> Option<u32> {
    if let [prefix, tail @ ..] = field.as_bytes()
        && prefix.is_ascii_uppercase()
        && tail.len() == 4
        && tail.iter().all(u8::is_ascii_digit)
    {
        let offset = b"ABCDEFGHJKLMNPQRSTUVWXYZ"
            .iter()
            .position(|b| b == prefix)?;
        return Some((offset as u32 + 10) * 10_000 + field[1..].parse::<u32>().ok()?);
    }
    let n = field.trim();
    n.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| n.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}
fn identity(line: &str) -> (Option<u32>, Option<String>) {
    if !line.is_ascii() || !line.starts_with("1 ") {
        return (None, None);
    }
    let id = line.get(2..7).and_then(catalogue_number);
    let cospar = line
        .get(9..line.len().min(17))
        .map(str::trim)
        .filter(|s| {
            (6..=8).contains(&s.len())
                && s[..5].bytes().all(|b| b.is_ascii_digit())
                && s[5..].bytes().all(|b| b.is_ascii_uppercase())
        })
        .map(|s| {
            let year = s[..2].parse::<u32>().expect("two digits");
            format!("{}-{}", year + if year < 57 { 2000 } else { 1900 }, &s[2..])
        });
    (id, cospar)
}
fn epoch(
    id: Option<u32>,
    first: Option<&str>,
    second: Option<&str>,
) -> (Option<String>, &'static str) {
    use spacesafety_gp::{TleEpochError, checked_tle_epoch, chrono::SecondsFormat};
    let (Some(first), Some(second)) = (first, second) else {
        return (None, "missing_pair");
    };
    let Some(id) = id else {
        return (None, "unassigned");
    };
    match checked_tle_epoch(id, first, second) {
        Ok(dt) => (
            Some(dt.to_rfc3339_opts(SecondsFormat::Nanos, true)),
            "valid",
        ),
        Err(TleEpochError::Identity) => (None, "identity_conflict"),
        Err(TleEpochError::Format) => (None, "invalid_format"),
        Err(TleEpochError::Date) => (None, "invalid_date"),
        Err(TleEpochError::Orbit) => (None, "invalid_orbit"),
    }
}
impl Record {
    pub(super) fn populated(&self, path: &str) -> bool {
        match path {
            "tle1" => self.norad_id > 0 || self.cospar_id.is_some(),
            "sources" => !self.source_urls.is_empty(),
            "name" => self.name.is_some(),
            "altName" => self.alt_name.is_some(),
            "Mass" => self.mass_raw.is_some(),
            "adcs" => self.adcs.is_some(),
            "equipment" => self.equipment.is_some(),
            "launchPad" => self.launch_pad.is_some(),
            "mission" => self.mission.is_some(),
            "payload" => self.payload.is_some(),
            "stableDate" => self.stable_date.is_some(),
            "status" => self.status.is_some(),
            "transmitterFrequencies" => self.transmitter_frequencies.is_some(),
            "vmag" => self.vmag.is_some(),
            "type" => self.kind.is_some(),
            "launchDate" => self.launch_date.is_some(),
            "country" => self.country.is_some(),
            "owner" => self.owner.is_some(),
            "launchSite" => self.launch_site.is_some(),
            "launchVehicle" => self.launch_vehicle.is_some(),
            "manufacturer" => self.manufacturer.is_some(),
            "bus" => self.bus.is_some(),
            "configuration" => self.configuration.is_some(),
            "shape" => self.shape.is_some(),
            "launchMass" => self.launch_mass_kg.is_some(),
            "dryMass" => self.dry_mass_kg.is_some(),
            "length" => self.length_m.is_some(),
            "diameter" => self.diameter_m.is_some(),
            "span" => self.span_m.is_some(),
            "motor" => self.motor.is_some(),
            "rcs" => self.rcs_m2.is_some(),
            "purpose" => self.purpose.is_some(),
            "source" => self.source.is_some(),
            _ => false,
        }
    }

    pub(super) fn parse(
        v: &Value,
        requested: Option<u32>,
        include_tle: bool,
    ) -> Result<Option<Self>> {
        let record = Self::project(v, requested, include_tle)?;
        Ok(record.has_identity().then_some(record))
    }
    pub(super) fn has_identity(&self) -> bool {
        self.norad_id > 0 || self.cospar_id.is_some()
    }
    pub(super) fn project(v: &Value, requested: Option<u32>, include_tle: bool) -> Result<Self> {
        if !v.is_object() {
            return Err("invalid catalogue row".into());
        }
        let read = |bulk: &str, single: &str| {
            if requested.is_some() {
                &v[single]
            } else {
                &v[bulk]
            }
        };
        let text = |bulk: &str, single: &str| {
            read(bulk, single)
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let positive = |bulk: &str, single: &str| {
            let value = read(bulk, single);
            value
                .as_f64()
                .or_else(|| value.as_str()?.trim().parse().ok())
                .filter(|n| n.is_finite() && *n > 0.)
        };
        let line = text("tle1", "TLE_LINE_1");
        let line2 = text("tle2", "TLE_LINE_2");
        let (numeric, cospar_id) = identity(line.as_deref().unwrap_or_default());
        if requested.is_some() && numeric.is_some() && numeric != requested {
            return Err("different NORAD".into());
        }
        let norad_id = requested.or(numeric).unwrap_or_default();
        let (tle_epoch, tle_epoch_status) = epoch(numeric, line.as_deref(), line2.as_deref());
        let mut source_urls = vec![];
        urls(read("sources", "reference_urls"), &mut source_urls);
        let tle = |line: Option<String>, prefix: &str| {
            line.filter(|s| {
                include_tle
                    && s.starts_with(prefix)
                    && s.len() <= 80
                    && s.is_ascii()
                    && !s.contains(['\n', '\r'])
            })
        };
        Ok(Self {
            norad_id,
            cospar_id,
            name: text("name", "NAME"),
            alt_name: text("altName", "ALT_NAME"),
            mass_raw: requested.is_none().then(|| text("Mass", "Mass")).flatten(),
            adcs: text("adcs", "ADCS"),
            equipment: text("equipment", "EQUIPMENT"),
            launch_pad: text("launchPad", "LAUNCH_PAD"),
            mission: text("mission", "MISSION"),
            payload: text("payload", "PAYLOAD"),
            stable_date: text("stableDate", "STABLE_DATE"),
            status: text("status", "STATUS"),
            transmitter_frequencies: text("transmitterFrequencies", "TRANSMITTER_FREQUENCIES"),
            vmag: read("vmag", "VMAG").as_f64().filter(|v| v.is_finite()),
            kind: read("type", "TYPE").as_i64(),
            launch_date: text("launchDate", "LAUNCH_DATE"),
            country: text("country", "COUNTRY"),
            owner: text("owner", "OWNER"),
            launch_site: text("launchSite", "LAUNCH_SITE"),
            launch_vehicle: text("launchVehicle", "LAUNCH_VEHICLE"),
            manufacturer: text("manufacturer", "MANUFACTURER"),
            bus: text("bus", "BUS"),
            configuration: text("configuration", "CONFIGURATION"),
            shape: text("shape", "SHAPE"),
            launch_mass_kg: positive("launchMass", "LAUNCH_MASS"),
            dry_mass_kg: positive("dryMass", "DRY_MASS"),
            length_m: positive("length", "LENGTH"),
            diameter_m: positive("diameter", "DIAMETER"),
            span_m: positive("span", "SPAN"),
            motor: text("motor", "MOTOR"),
            rcs_m2: positive("rcs", "RCS"),
            purpose: text("purpose", "PURPOSE"),
            source: text("source", "ELSET_SOURCE"),
            source_urls,
            tle_epoch,
            tle_epoch_status,
            tle1: tle(line, "1 "),
            tle2: tle(line2, "2 "),
        })
    }
}
