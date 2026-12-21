use crate::{Result, number, scenario};
use serde_json::{Value, json};
use spaceenv::{
    atmosphere::{Nrlmsise00Activity, Nrlmsise00Ap, Nrlmsise00Input, nrlmsise00},
    flux::{ActivityDate, CelestrakFile, FluxQualifier},
};
use stkcraft_time::calendar::{gregorian_to_jdn, jdn_to_gregorian};

fn day(d: ActivityDate) -> i64 {
    gregorian_to_jdn(d.year(), d.month(), d.day())
}
pub(crate) fn iso(d: ActivityDate) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}
fn date(s: &str) -> Result<ActivityDate> {
    let mut fields = s.split('-');
    let mut next = || fields.next().ok_or("missing date field");
    let d = ActivityDate::new(next()?.parse()?, next()?.parse()?, next()?.parse()?)?;
    if iso(d) != s {
        return Err("expected YYYY-MM-DD".into());
    }
    Ok(d)
}
pub(crate) fn eop(text: &str) -> Result<Value> {
    let mut lines = text.lines();
    if lines.next() != Some("DATE,MJD,X,Y,UT1-UTC,LOD,DPSI,DEPS,DX,DY,DAT,DATA_TYPE") {
        return Err("unexpected EOP header".into());
    }
    let mut previous = None;
    let mut latest = None;
    let mut predictions = 0;
    for line in lines {
        let row: Vec<_> = line.split(',').collect();
        if row.len() != 12 {
            return Err("invalid EOP columns".into());
        }
        let mjd = day(date(row[0])?) - 2400001;
        if row[1].parse::<i64>()? != mjd || previous.is_some_and(|prev| prev + 1 != mjd) {
            return Err("inconsistent EOP date sequence".into());
        }
        previous = Some(mjd);
        let v = row[2..11]
            .iter()
            .map(|s| number(s))
            .collect::<Result<Vec<_>>>()?;
        match row[11] {
            "O" if predictions == 0 => latest = Some((row[0], v)),
            "P" => predictions += 1,
            _ => return Err("unexpected EOP quality/order".into()),
        }
    }
    let (d, v) = latest.ok_or("no observed EOP")?;
    Ok(
        json!({"last_observed_utc":d,"x_arcsec":v[0],"y_arcsec":v[1],"ut1_minus_utc_s":v[2],"lod_s":v[3],"tai_minus_utc_s":v[8],"predicted_rows":predictions}),
    )
}

pub fn overview(sw: &str, orientation: &str) -> Result<Value> {
    Ok(
        json!({"source":"CelesTrak format, caller-supplied snapshots","eop":eop(orientation)?,"weather":space_weather(sw)?}),
    )
}

pub(crate) fn space_weather(sw: &str) -> Result<Value> {
    let file = CelestrakFile::parse(sw)?;
    let mut counts = [0usize; 4];
    let mut last = None;
    for r in file.records() {
        use FluxQualifier::*;
        let i = match r.qualifier {
            Observed => {
                if r.f107_observed_sfu.is_some() {
                    last = Some(r)
                }
                0
            }
            Interpolated => 1,
            Predicted45Day => 2,
            PredictedMonthly => 3,
        };
        counts[i] += 1;
    }
    let r = last.ok_or("no measured F10.7")?;
    Ok(
        json!({"quality_counts":{"OBS":counts[0],"INT":counts[1],"PRD":counts[2],"PRM":counts[3]},"last_flux_observed_utc":iso(r.date),"kp_tenths":r.kp_tenths,"ap_3h":r.ap_3h,"ap_daily":r.ap_daily,
        "observed_sfu":r.f107_observed_sfu,"adjusted_sfu":r.f107_adjusted_sfu,"center81_sfu_may_include_predictions":r.observed_center81_sfu,"trailing81_sfu":r.observed_last81_sfu}),
    )
}

pub struct Point {
    pub utc_seconds: f64,
    pub altitude_m: f64,
    pub latitude_rad: f64,
    pub longitude_rad: f64,
    pub solar_hours: f64,
}

fn drivers(file: &CelestrakFile, d: ActivityDate, seconds: f64) -> Result<Nrlmsise00Activity> {
    if !(0.0..86400.).contains(&seconds) {
        return Err("invalid UTC seconds".into());
    }
    let at = |offset: i64| {
        let (y, m, d) = jdn_to_gregorian(day(d) + offset);
        file.on_date(ActivityDate::new(y, m, d)?)
    };
    for offset in -40..=40 {
        let row = at(offset)?;
        if row.qualifier != FluxQualifier::Observed || row.f107_observed_sfu.is_none() {
            return Err(format!(
                "requires measured F10.7 for all 81 days, rejected {}",
                iso(row.date)
            )
            .into());
        }
    }
    Ok(Nrlmsise00Activity {
        daily_f107_sfu: at(-1)?.f107_observed_sfu.ok_or("missing flux")?,
        mean81_f107_sfu: at(0)?.observed_center81_sfu.ok_or("no centered flux")?,
        ap: Nrlmsise00Ap::History(file.msise00_ap_history(d, (seconds / 10800.) as u8)?),
    })
}
pub fn atmosphere(sw: &str, utc: &str, p: Point, extra: &[String]) -> Result<Value> {
    let d = date(utc)?;
    let file = CelestrakFile::parse(sw)?;
    let activity = drivers(&file, d, p.utc_seconds)?;
    let Nrlmsise00Ap::History(ap) = activity.ap else {
        return Err("missing history".into());
    };
    let input = Nrlmsise00Input {
        day_of_year: (day(d) - gregorian_to_jdn(d.year(), 1, 1) + 1) as u16,
        utc_seconds: p.utc_seconds,
        altitude_m: p.altitude_m,
        latitude_rad: p.latitude_rad,
        longitude_rad: p.longitude_rad,
        local_apparent_solar_time_hours: p.solar_hours,
        activity,
    };
    let out = nrlmsise00(&input)?;
    let s = out.species;
    let mut result = json!({"mode":"historical model, caller-supplied CelesTrak format","utc_date":utc,"utc_seconds":p.utc_seconds,"height_m":p.altitude_m,"latitude_rad":p.latitude_rad,"longitude_rad":p.longitude_rad,"apparent_solar_hours":p.solar_hours,
        "previous_flux_sfu":activity.daily_f107_sfu,"center81_sfu":activity.mean81_f107_sfu,"ap_history":ap,
        "gtd7_kg_m3":out.density_kg_m3,"gtd7d_kg_m3":out.effective_density_kg_m3,"temperature_k":out.temperature_k,"exospheric_k":out.exospheric_temperature_k,
        "species_per_m3":{"He":s.he_m3,"O":s.o_m3,"N2":s.n2_m3,"O2":s.o2_m3,"Ar":s.ar_m3,"H":s.h_m3,"N":s.n_m3,"anomalous_O":s.anomalous_o_m3}});
    if !extra.is_empty() {
        result["drag"] = scenario::drag(out.effective_density_kg_m3, extra)?;
    }
    Ok(result)
}

pub(crate) const SW_HEADER: &str = "DATE,BSRN,ND,KP1,KP2,KP3,KP4,KP5,KP6,KP7,KP8,KP_SUM,AP1,AP2,AP3,AP4,AP5,AP6,AP7,AP8,AP_AVG,CP,C9,ISN,F10.7_OBS,F10.7_ADJ,F10.7_DATA_TYPE,F10.7_OBS_CENTER81,F10.7_OBS_LAST81,F10.7_ADJ_CENTER81,F10.7_ADJ_LAST81\n";

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn csv() -> String {
        let mut text = String::from(SW_HEADER);
        for i in -40..=40 {
            let (y, m, d) = jdn_to_gregorian(day(date("2024-03-01").unwrap()) + i);
            let flux = 150 + i;
            text += &format!(
                "{y:04}-{m:02}-{d:02},1,1,0,0,0,0,0,0,0,0,0,1,2,3,4,5,6,7,8,5,0,0,0,{flux},199,OBS,150,132,133,134\n"
            );
        }
        text
    }
    fn sample(sw: &str) -> Result<Nrlmsise00Activity> {
        drivers(&CelestrakFile::parse(sw)?, date("2024-03-01")?, 0.)
    }
    #[test]
    fn previous_leap_day_and_cross_midnight_ap() {
        let a = sample(&csv()).unwrap();
        assert_eq!(a.daily_f107_sfu, 149.);
        assert_eq!(a.mean81_f107_sfu, 150.);
        assert_eq!(a.ap, Nrlmsise00Ap::History([5., 1., 8., 7., 6., 4.5, 4.5]));
    }
    #[test]
    fn refuse_forecasts_gaps_and_malformed_data() {
        let s = csv();
        for bad in [
            s.replace("190,199,OBS", "190,199,PRD"),
            s.replace("149,199,OBS", "149,199,INT"),
            s.replace("1,2,3,4,5,6,7,8", "1,2,3,4,5,6,7,"),
            s.replace("KP_SUM", "SUM"),
            s.replace("2024-02-29", "2024-02-28"),
            s.lines().take(81).collect::<Vec<_>>().join("\n"),
        ] {
            assert!(sample(&bad).is_err())
        }
    }
    #[test]
    fn eop_separates_forecast_and_checks_mjd() {
        let s = "DATE,MJD,X,Y,UT1-UTC,LOD,DPSI,DEPS,DX,DY,DAT,DATA_TYPE\n2021-01-01,59215,0,0,0,0,0,0,0,0,37,O\n2021-01-02,59216,1,1,1,1,1,1,1,1,37,P";
        assert_eq!(eop(s).unwrap()["last_observed_utc"], "2021-01-01");
        assert!(eop(&s.replace("59216", "59217")).is_err());
    }
}
