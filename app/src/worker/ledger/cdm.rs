use super::super::wire::CloseApproach;
use super::{Dispatch, utc};
use crate::Result;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

struct Party {
    object: String,
    name: String,
    maneuverable: bool,
    operator: String,
    organization: String,
    radius_m: f64,
    source: String,
    created: String,
    hypothetical: bool,
}
impl Party {
    fn load(tx: &Transaction<'_>, id: &str) -> Result<Self> {
        Ok(tx.query_row("SELECT o.id,o.object_name,o.maneuverability,o.operator_id,coalesce(p.name,'UNKNOWN'),
            o.hard_body_radius,t.state_source,t.created_at,t.upload_type='hypothetical'
            FROM trajectories t JOIN objects o ON o.id=t.object_id LEFT JOIN operators p ON p.id=o.operator_id
            WHERE t.id=?1",[id],|r|Ok(Self{object:r.get(0)?,name:r.get(1)?,maneuverable:r.get(2)?,
            operator:r.get(3)?,organization:r.get(4)?,radius_m:r.get(5)?,source:r.get(6)?,created:r.get(7)?,hypothetical:r.get(8)?}))?)
    }
    fn object_json(&self, cov: Option<[f64; 3]>) -> Value {
        json!({"OBJECT":self.name,"OBJECT_DESIGNATOR":self.object,"CATALOG_NAME":self.organization,
            "MANEUVERABLE":self.maneuverable,"REF_FRAME":"J2000","HARD_BODY_RADIUS":(self.radius_m>0.).then_some(self.radius_m),
            "COVARIANCE_MATRIX":cov})
    }
}

fn uuid(tx: &Transaction<'_>) -> Result<String> {
    Ok(tx.query_row("SELECT lower(hex(randomblob(4))||'-'||hex(randomblob(2))||'-4'||substr(hex(randomblob(2)),2)
        ||'-'||substr('89ab',1+(random() & 3),1)||substr(hex(randomblob(2)),2)||'-'||hex(randomblob(6)))",[],|r|r.get(0))?)
}

fn event(tx: &Transaction<'_>, a: &Party, b: &Party, gps: i128, at: &str) -> Result<String> {
    let mut q = tx.prepare(
        "SELECT id,first_cdm_tca_gps_nanos FROM events WHERE
       (object1_id=?1 AND object2_id=?2) OR (object1_id=?2 AND object2_id=?1) ORDER BY rowid",
    )?;
    let mut rows = q.query([&a.object, &b.object])?;
    while let Some(row) = rows.next()? {
        if let Some(n) = row
            .get::<_, Option<String>>(1)?
            .and_then(|s| s.parse::<i128>().ok())
            && n.abs_diff(gps) <= 1_200_000_000_000
        {
            let id = row.get::<_, String>(0)?;
            tx.execute(
                "UPDATE events SET updated_time=?2 WHERE id=?1",
                params![id, at],
            )?;
            return Ok(id);
        }
    }
    let id = uuid(tx)?;
    tx.execute("INSERT INTO events(id,object1_id,object1_name,object1_maneuverable,operator1_id,operator1_name,
        object2_id,object2_name,object2_maneuverable,operator2_id,operator2_name,
        first_cdm_tca_gps_nanos,creation_time,updated_time) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13)",
        params![id,a.object,a.name,a.maneuverable,a.operator,a.organization,b.object,b.name,b.maneuverable,
        b.operator,b.organization,gps.to_string(),at])?;
    Ok(id)
}

fn document(id: &str, at: &str, tca: &str, a: &Party, b: &Party, e: &CloseApproach) -> Value {
    let mut comments = vec![];
    if e.probability_of_collision.is_none() {
        comments.push("COMMENT_FAILED_COLLISION_PROBABILITY_CALCULATION_ALFANO = Collision probability calculation failed.".to_string());
        if !e.pc_failure_reason.is_empty() {
            comments.push(format!(
                "COMMENT_PC_FAILURE_REASON = {}",
                e.pc_failure_reason
            ));
        }
    }
    if e.low_relative_speed {
        comments.push("COMMENT_LOW_RELATIVE_VELOCITY_2D_ALFANO = Two-dimensional probability may be inaccurate at low relative velocity.".into());
    }
    let cov = [e.cov_xx, e.cov_xy, e.cov_yy];
    let cov = (cov != [0.; 3]).then_some(cov);
    json!({"CCSDS_CDM_VERS":"1.0","CREATION_DATE":at,"ORIGINATOR":"SPACESAFETY",
        "MESSAGE_ID":id,"COMMENT":comments,"TCA":tca,"MISS_DISTANCE":e.miss_distance_km,
        "RELATIVE_SPEED":e.relative_speed_km_s,"RELATIVE_POSITION_R":e.rtn_r,
        "RELATIVE_POSITION_T":e.rtn_t,"RELATIVE_POSITION_N":e.rtn_n,
        "COLLISION_PROBABILITY":e.probability_of_collision,"OBJECT1":a.object_json(cov),"OBJECT2":b.object_json(cov)})
}

pub(super) fn persist(
    tx: &Transaction<'_>,
    d: &Dispatch,
    approaches: &[CloseApproach],
    at: &str,
) -> Result<()> {
    let a = Party::load(tx, &d.primary)?;
    let b = Party::load(tx, &d.secondary)?;
    if a.object == b.object
        || approaches.len() > 4096
        || [a.radius_m, b.radius_m]
            .iter()
            .any(|r| !r.is_finite() || *r < 0.)
    {
        return Err("invalid pair metadata or event count".into());
    }
    let hypothetical = a.hypothetical || b.hypothetical;
    for e in approaches {
        if !(1_483_228_800_000..4_102_444_800_000).contains(&e.tca_epoch_ms)
            || [
                e.miss_distance_km,
                e.total_miss_distance_km,
                e.relative_speed_km_s,
            ]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.)
            || [e.rtn_r, e.rtn_t, e.rtn_n, e.cov_xx, e.cov_xy, e.cov_yy]
                .iter()
                .any(|v| !v.is_finite())
            || (e.rtn_r.hypot(e.rtn_t).hypot(e.rtn_n) - e.total_miss_distance_km).abs() > 1e-8
            || e.miss_distance_km > e.total_miss_distance_km + 1e-8
            || e.pc_failure_reason.len() > 256
            || e.pc_failure_reason.contains(['\r', '\n'])
            || e.probability_of_collision.is_some_and(|p| {
                !(0.0..=1.).contains(&p)
                    || a.radius_m <= 0.
                    || b.radius_m <= 0.
                    || !e.pc_failure_reason.is_empty()
                    || e.cov_xx <= 0.
                    || e.cov_yy <= 0.
                    || e.cov_xx * e.cov_yy <= e.cov_xy * e.cov_xy
            })
        {
            return Err("invalid close approach".into());
        }
        // Match the existing service's post-2017 GPS offset and integer nanoseconds.
        let gps = (i128::from(e.tca_epoch_ms) - 315_964_800_000 + 18_000) * 1_000_000;
        let event_id = if hypothetical {
            None
        } else {
            Some(event(tx, &a, &b, gps, at)?)
        };
        if let Some(event_id) = &event_id {
            tx.execute("UPDATE cdms SET is_active=0 WHERE event_id=?1 AND trajectory1_source=?2 AND trajectory2_source=?3",
              params![event_id,a.source,b.source])?;
        }
        let id = uuid(tx)?;
        let file = document(&id, at, &utc(tx, e.tca_epoch_ms)?, &a, &b, e);
        let seq: i64 = tx.query_row(
            "INSERT INTO stream_seq(name,value) VALUES('cdms',1)
           ON CONFLICT(name) DO UPDATE SET value=value+1 RETURNING value",
            [],
            |r| r.get(0),
        )?;
        tx.execute("INSERT INTO cdms(id,event_id,created_at,
          trajectory1_id,trajectory1_source,trajectory1_created_at,object1_id,object1_name,object1_maneuverable,operator1_id,operator1_name,
          trajectory2_id,trajectory2_source,trajectory2_created_at,object2_id,object2_name,object2_maneuverable,operator2_id,operator2_name,
          probability_of_collision,tca_gps_nanos,miss_distance_km,total_miss_distance_km,relative_speed_km_s,
          rtn_r,rtn_t,rtn_n,cov_xx,cov_xy,cov_yy,file_json,is_hypothetical,seq)
          VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
          params![id,event_id,at,d.primary,a.source,a.created,a.object,a.name,a.maneuverable,a.operator,a.organization,
          d.secondary,b.source,b.created,b.object,b.name,b.maneuverable,b.operator,b.organization,
          e.probability_of_collision,gps.to_string(),e.miss_distance_km,e.total_miss_distance_km,e.relative_speed_km_s,
          e.rtn_r,e.rtn_t,e.rtn_n,e.cov_xx,e.cov_xy,e.cov_yy,file.to_string(),hypothetical,seq])?;
    }
    Ok(())
}
