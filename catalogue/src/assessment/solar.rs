//! Read the bounded NOAA GOES long-channel snapshot, without network access.
use super::*;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct XraySample {
    pub at: Time,
    pub satellite: u64,
    pub flux_w_m2: f64,
}

#[derive(Debug, Serialize)]
pub struct SolarFlux {
    pub received_at: Time,
    /// A more recent check has started, without a newer successful receipt.
    pub cached: bool,
    pub stale: bool,
    pub latest: XraySample,
    pub peak_24h: Option<XraySample>,
    pub sampled_minutes_24h: usize,
    #[serde(skip)]
    pub samples: Vec<XraySample>,
}

#[derive(serde::Deserialize)]
struct Raw {
    at: i64,
    satellite: u64,
    flux: f64,
}

impl SolarFlux {
    /// Latest known reading plus the half-open interval (at - 24h, at].
    pub fn read(db: &Connection, at_ms: i64) -> Result<Option<Self>> {
        let at = assessment_time(at_ms)?;
        if !db.table_exists(None, "observation_feed")? {
            return Ok(None);
        }
        let row = db.query_row(
            "SELECT received_at, coalesce(checked_at>received_at AND checked_at<=?1,0), CAST(payload AS BLOB)
             FROM observation_feed WHERE source='solar' AND typeof(received_at)='integer'
             AND received_at BETWEEN 1 AND ?1 AND typeof(payload)='text'
             AND length(CAST(payload AS BLOB))<=524288",
            [at_ms], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,bool>(1)?,r.get::<_,Vec<u8>>(2)?))
        ).optional()?;
        let Some((received, cached, bytes)) = row else {
            return Ok(None);
        };
        let Ok(rows) = serde_json::from_slice::<Vec<Raw>>(&bytes) else {
            return Ok(None);
        };
        if rows.len() > 1440 {
            return Ok(None);
        }
        let mut samples: Vec<_> = rows
            .into_iter()
            .filter(|r| {
                (1..=received).contains(&r.at)
                    && r.satellite > 0
                    && r.flux > 0.
                    && (r.flux * 1e9).is_finite()
            })
            .map(|r| XraySample {
                at: Time::from_timestamp_millis(r.at).unwrap(),
                satellite: r.satellite,
                flux_w_m2: r.flux,
            })
            .collect();
        samples.sort_by_key(|r| std::cmp::Reverse(r.at));
        samples.dedup_by_key(|r| r.at);
        let Some(&latest) = samples.first() else {
            return Ok(None);
        };
        samples.retain(|r| at - r.at < Duration::days(1));
        let sampled_minutes_24h = samples
            .iter()
            .map(|r| (at - r.at).num_minutes())
            .collect::<BTreeSet<_>>()
            .len();
        let peak_24h = samples
            .iter()
            .rev()
            .max_by(|a, b| a.flux_w_m2.total_cmp(&b.flux_w_m2))
            .copied();
        Ok(Some(Self {
            received_at: assessment_time(received)?,
            cached,
            stale: at - latest.at > Duration::minutes(30),
            latest,
            peak_24h,
            sampled_minutes_24h,
            samples,
        }))
    }
}
