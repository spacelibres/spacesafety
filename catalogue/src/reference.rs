//! Independent SATCAT descriptors, never candidates in the four-site resolver.
use super::*;
use fusion::{ORBIT_SUMMARY_FIELDS as KEYS, Object};

pub(super) fn read_reference(
    db: &Connection,
    obj: &Object,
    include: &dyn Fn(&str) -> bool,
) -> Result<Option<Value>> {
    if !obj.quarantine.is_empty()
        || !KEYS.iter().any(|k| include(k))
        || KEYS.iter().any(|k| obj.fields.contains_key(k))
    {
        return Ok(None);
    }
    let Some(key) = obj
        .records
        .iter()
        .find(|r| r.table == "space_track_satcat")
        .and_then(|r| r.values.get("cospar_id"))
        .filter(|k| fusion::complete_cospar(k))
    else {
        return Ok(None);
    };
    if !obj
        .records
        .iter()
        .any(|r| r.table == "sb_reference" && r.values.get("cospar_id") == Some(key))
        || !db.table_exists(None, "ct_satcat")?
    {
        return Ok(None);
    }
    let schema = db.prepare("SELECT * FROM main.ct_satcat LIMIT 0")?;
    let names = schema.column_names();
    if [
        "norad",
        "intl",
        "period",
        "inclination",
        "apogee",
        "perigee",
        "data_status",
        "center",
        "orbit_type",
        "decay",
    ]
    .iter()
    .any(|n| !names.contains(n))
    {
        return Ok(None);
    }
    let id = obj.norad_id;
    let mut stmt = db.prepare(
        "SELECT period,inclination,apogee,perigee,data_status
        FROM main.ct_satcat WHERE norad=?1 AND intl=?2 AND center='EA' AND orbit_type='ORB'
        AND trim(coalesce(decay,''))='' AND data_status IN ('NEA','NCE','NIE','')
        AND (SELECT count(*) FROM main.ct_satcat WHERE norad=?1 OR intl=?2)=1
        AND (SELECT count(*) FROM main.sb_reference WHERE norad_id=?1 OR cospar_id=?2)=1
        AND (SELECT count(*) FROM main.space_track_satcat WHERE norad_id=?1 OR intl_des=?2)=1",
    )?;
    let mut rows = stmt.query(rusqlite::params![id, key])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let mut values = [0.0; 4];
    for (i, v) in values.iter_mut().enumerate() {
        let Ok(n) = row.get::<_, f64>(i) else {
            return Ok(None);
        };
        if !n.is_finite() {
            return Ok(None);
        }
        *v = n;
    }
    let [period, inc, high, low] = values;
    if !(80.0..=130.0).contains(&period)
        || !(0.0..=180.0).contains(&inc)
        || low < 0.0
        || high < low
        || high >= 2000.0
    {
        return Ok(None);
    }
    let mut fields = json!({});
    for (k, v) in KEYS.into_iter().zip(values) {
        if include(k) {
            fields[k] = json!(v);
        }
    }
    Ok(Some(
        json!({"provider":"celestrak","table":"ct_satcat","usage":"catalogue_only","data_status":row.get::<_,String>(4)?,"fields":fields}),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_projection() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE space_track_satcat(norad_id,intl_des,period_min);
            INSERT INTO space_track_satcat VALUES(42,'2011-006D',NULL);
            CREATE TABLE sb_reference(norad_id,cospar_id);
            INSERT INTO sb_reference VALUES(42,'2011-006D');
            CREATE TABLE ct_satcat(norad,intl,period,inclination,apogee,perigee,data_status,center,orbit_type,decay);
            INSERT INTO ct_satcat VALUES(42,'2011-006D',90,0,300,250,'NEA','EA','ORB',NULL);").unwrap();
        let fetch = || lookup(&db, None, 42).unwrap()["public_orbit_reference"].clone();
        let before = fetch();
        db.execute_batch("CREATE INDEX st_satcat_intl_idx ON space_track_satcat(intl_des) WHERE intl_des IS NOT NULL;
            CREATE INDEX sb_reference_cospar_idx ON sb_reference(cospar_id) WHERE cospar_id IS NOT NULL;
            CREATE INDEX ct_satcat_intl_idx ON ct_satcat(intl) WHERE intl IS NOT NULL;").unwrap();
        assert_eq!(fetch(), before);
        let v = find_filtered(&db, None, 42, &|k| k == "inclination_deg")
            .unwrap()
            .unwrap();
        assert_eq!(
            v["public_orbit_reference"]["fields"],
            json!({"inclination_deg":0.0})
        );
        assert_eq!(v["selected_fields"], 0);
        assert!(
            find_filtered(&db, None, 42, &|k| k == "name")
                .unwrap()
                .unwrap()["public_orbit_reference"]
                .is_null()
        );
        for sql in [
            "UPDATE space_track_satcat SET period_min=90",
            "UPDATE ct_satcat SET intl='2011-006X'",
            "UPDATE ct_satcat SET perigee=400",
            "UPDATE ct_satcat SET period=NULL",
            "UPDATE ct_satcat SET apogee=2000",
            "UPDATE ct_satcat SET decay='2025'",
            "INSERT INTO sb_reference VALUES(43,'2011-006D')",
            "INSERT INTO space_track_satcat VALUES(43,'2011-006D',NULL)",
            "INSERT INTO ct_satcat SELECT 43,intl,period,inclination,apogee,perigee,data_status,center,orbit_type,decay FROM ct_satcat",
            "INSERT INTO ct_satcat SELECT * FROM ct_satcat",
            "UPDATE ct_satcat SET data_status='unknown'",
        ] {
            db.execute_batch("SAVEPOINT fixture").unwrap();
            db.execute_batch(sql).unwrap();
            assert!(fetch().is_null(), "{sql}");
            db.execute_batch("ROLLBACK TO fixture; RELEASE fixture")
                .unwrap();
        }
        assert_eq!(fetch()["data_status"], "NEA");
    }
}
