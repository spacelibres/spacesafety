use super::*;
use spacesafety::batch::{Options, Outcome, Track};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    frame: String,
    #[serde(default = "default_window")]
    window_ms: i64,
    tracks: Vec<Input>,
}
fn default_window() -> i64 {
    Options::default().window_ms
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: String,
    radius_m: Option<f64>,
    samples: Vec<Point>,
}
pub(super) fn schema(track: &Value) -> Value {
    json!({"type":"object","additionalProperties":false,"required":["frame","tracks"],"properties":{
        "frame":{"const":"EME2000","type":"string"},
        "window_ms":{"type":"integer","minimum":0,"maximum":86400000,"default":default_window()},
        "tracks":{"type":"array","minItems":2,"maxItems":16,"items":{
            "type":"object","additionalProperties":false,"required":["id","samples"],"properties":{
                "id":{"type":"string","minLength":1,"maxLength":128,"description":"Unique id up to 128 UTF-8 bytes"},
                "samples":track,"radius_m":{"type":["number","null"],"exclusiveMinimum":0}
            }
        }}
    }})
}
pub(super) fn run(args: Value) -> Result<Value> {
    let q: Request = serde_json::from_value(args)?;
    if q.frame != "EME2000"
        || !(0..=86400000).contains(&q.window_ms)
        || !(2..=16).contains(&q.tracks.len())
        || q.tracks.iter().map(|t| t.samples.len()).sum::<usize>() > 4096
    {
        return Err(
            "expected EME2000, window 0-86400000 ms and 2-16 tracks, up to 4096 points total"
                .into(),
        );
    }
    let inputs = q
        .tracks
        .into_iter()
        .map(|t| Ok((t.id, t.radius_m, track(t.samples)?)))
        .collect::<Result<Vec<_>>>()?;
    let tracks = inputs
        .iter()
        .map(|(id, radius_m, samples)| Track {
            id,
            samples,
            radius_m: *radius_m,
        })
        .collect::<Vec<_>>();
    let report = Options {
        window_ms: q.window_ms,
        max_events: 256,
    }
    .screen(&tracks)?;
    let (mut screened, mut excluded, mut no_overlap) = (0, 0, 0);
    let mut pairs = Vec::with_capacity(report.pairs.len());
    for p in report.pairs {
        let mut row =
            json!({"primary":p.primary,"secondary":p.secondary,"overlap_ms":p.overlap_ms});
        match p.outcome {
            Outcome::NoOverlap => {
                no_overlap += 1;
                row["status"] = json!("no_overlap");
            }
            Outcome::Excluded => {
                excluded += 1;
                row["status"] = json!("excluded");
            }
            Outcome::Screened(s) => {
                screened += 1;
                row["status"] = json!("screened");
                row["minimum_m"] = json!(s.minimum_m);
                row["closest_ms"] = json!(s.closest_ms);
                row["events"] = Value::Array(s.events.into_iter().map(event).collect());
            }
        }
        pairs.push(row);
    }
    Ok(
        json!({"frame":"EME2000","model":"linear interpolation, independent errors, short-encounter Gaussian Pc",
        "window_ms":q.window_ms,"targets":tracks.len(),"pairs":pairs,"event_count":report.event_count,
        "no_overlap":no_overlap,"excluded":excluded,"screened":screened}),
    )
}
