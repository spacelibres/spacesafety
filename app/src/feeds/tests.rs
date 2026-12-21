use super::*;
use crate::covariance::Position;
use rusqlite::params;
use std::fmt::Write;

const START: i64 = 1_735_689_600_000;
const TRI: &str = "1 0 2 0 0 3 0 0 0 1 0 0 0 0 1 0 0 0 0 0 1";
pub(crate) fn fixture(kind: &str) -> String {
    let mut text = String::from(match kind {
        "utc" => "UTC EME2000\n",
        "nasa" => "",
        "jspoc" => "JSpOC Ephemeris Report\n",
        "itc" => "created: test\nRTN\n",
        "oem" => {
            "CCSDS_OEM_VERS = 2.0\nMETA_START\nTIME_SYSTEM = UTC\nREF_FRAME = EME2000\nMETA_STOP\n"
        }
        "ocm" => {
            "CCSDS_OCM_VERS = 3.0\nMETA_START\nTIME_SYSTEM = UTC\nMETA_STOP\nTRAJ_START\nTRAJ_TYPE = CARTPV\nTRAJ_REF_FRAME = EME2000\nTRAJ_UNITS = [km,km,km,km/s,km/s,km/s]\n"
        }
        _ => unreachable!(),
    });
    for n in 0..6 {
        let label = match kind {
            "utc" => format!("2025/01/01 00:{n:02}:00.000"),
            "nasa" => format!("2500100{n:02}00"),
            "jspoc" | "itc" => format!("202500100{n:02}00.000"),
            _ => format!("2025-01-01T00:{n:02}:00Z"),
        };
        writeln!(text, "{label} 6900 0 0 0 0 7").unwrap();
        if kind == "itc" {
            writeln!(text, "{TRI}").unwrap();
        }
    }
    if kind == "ocm" {
        text.push_str("TRAJ_STOP\n");
    }
    text
}
fn add_cov(s: &mut String) {
    writeln!(s,"COV_START\nCOV_REF_FRAME = EME2000\nCOV_TYPE = CARTPV\nCOV_ORDERING = LTM\n2025-01-01T00:00:01Z {TRI}\n2025-01-01T00:01:01.001Z {TRI}\nCOV_STOP").unwrap();
}

#[test]
fn six_formats_same_epochs_and_states() {
    for kind in ["utc", "nasa", "jspoc", "itc", "oem", "ocm"] {
        let (samples, used) = parse::decode(&db(), kind, &fixture(kind)).unwrap();
        assert!(!used);
        assert_eq!(samples.len(), 6);
        for (i, s) in samples.iter().enumerate() {
            assert_eq!(s.epoch_ms, START + 60_000 * i as i64);
            assert_eq!(s.state.r, [6900., 0., 0.]);
            assert_eq!(s.state.v, [0., 0., 7.]);
            if kind == "itc" {
                assert_eq!(
                    s.position_covariance_km2,
                    Some([[1., 0., 0.], [0., 3., 0.], [0., 0., 2.]])
                );
            } else {
                assert!(s.position_covariance_km2.is_none())
            }
        }
    }
}

#[test]
fn malformed_units_times_and_data_are_rejected() {
    for (kind, a, b) in [
        ("ocm", "km", "m"),
        ("oem", "UTC", "TAI"),
        ("ocm", "EME2000", "ITRF_UNKNOWN"),
        ("oem", "EME2000", "TEME"),
        ("utc", "EME2000", "ITRF2000"),
        ("utc", "UTC", "GPS"),
        ("ocm", "TRAJ_STOP", ""),
        ("ocm", "CARTPV", "KEPLERIAN"),
        ("utc", "00:01:00", "00:00:00"),
        ("utc", "2025/01/01", "2025/02/29"),
        ("nasa", "25001", "25366"),
        ("jspoc", "JSpOC", "other"),
        ("itc", "RTN", "invalid"),
        ("itc", TRI, "1 2 3"),
        ("oem", "6900", "NaN"),
    ] {
        assert!(
            parse::decode(&db(), kind, &fixture(kind).replace(a, b)).is_err(),
            "{kind} {a}"
        )
    }
}

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA temp_store=MEMORY;
     CREATE TABLE trajectories(id TEXT PRIMARY KEY,object_id TEXT,file_format TEXT,point_count INTEGER,start_at TEXT,end_at TEXT,companion_id TEXT);
     CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
     CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);").unwrap();
    for (kind, obj, comp) in [
        ("itc", "a", Some("ocm")),
        ("ocm", "a", Some("itc")),
        ("utc", "b", None),
    ] {
        db.execute("INSERT INTO trajectories VALUES(?1,?2,?1,6,'2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',?3)",params![kind,obj,comp]).unwrap();
        let mut data = fixture(kind);
        if kind == "ocm" {
            add_cov(&mut data);
        }
        db.execute(
            "INSERT INTO trajectory_files VALUES(?1,?2)",
            params![kind, data],
        )
        .unwrap();
    }
    db
}

#[test]
fn paired_history_is_read_only_and_uses_own_matrix_first() {
    let db = db();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    for id in ["itc", "ocm"] {
        let t = load(&db, id, "a").unwrap();
        assert_eq!(t.id, "ocm");
        assert_eq!(t.donor.as_deref(), Some("itc"));
        assert_eq!(t.borrowed, 5);
        assert_eq!(t.samples[0].position_covariance_km2.unwrap()[1][1], 2.);
        assert_eq!(t.samples[1].position_covariance_km2.unwrap()[1][1], 3.);
        assert!(!t.summary().to_string().contains("CCSDS"));
    }
    assert!(load(&db, "itc", "b").is_err());
    let other = load(&db, "utc", "b").unwrap();
    assert_eq!(other.borrowed, 0);
    assert!(
        encounter::screen(
            &load(&db, "ocm", "a").unwrap().samples,
            &other.samples,
            None
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn rejects_cross_object_links_counts_and_oversize() {
    for sql in [
        "UPDATE trajectories SET companion_id='utc' WHERE id='itc'",
        "UPDATE trajectories SET companion_id='itc' WHERE id='itc'",
        "UPDATE trajectories SET companion_id='utc' WHERE id='ocm'",
        "UPDATE trajectories SET point_count=7 WHERE id='itc'",
        "UPDATE trajectories SET start_at='2025-01-01T00:00:01Z' WHERE id='ocm'",
        "UPDATE trajectory_files SET file_text=zeroblob(4194305) WHERE trajectory_id='ocm'",
    ] {
        let db = db();
        db.execute_batch(sql).unwrap();
        assert!(load(&db, "itc", "a").is_err(), "{sql}");
    }
}

#[test]
fn nearest_tie_and_borrow_boundary() {
    let db = db();
    let mut donor = read(&db, "itc", "a").unwrap().0;
    donor.samples.truncate(2);
    donor.samples[1].epoch_ms = START + 600_000;
    let later: Position = [[4., 0., 0.], [0., 4., 0.], [0., 0., 4.]];
    donor.samples[1].position_covariance_km2 = Some(later);
    let mut t = read(&db, "ocm", "a").unwrap().0;
    t.samples.truncate(3);
    for (s, dt) in t.samples.iter_mut().zip([300_000, 300_001, 900_001]) {
        s.epoch_ms = START + dt;
        s.position_covariance_km2 = None;
    }
    let t = combine(t, donor);
    assert_eq!(t.borrowed, 2);
    assert_eq!(t.samples[0].position_covariance_km2.unwrap()[0][0], 1.);
    assert_eq!(t.samples[1].position_covariance_km2, Some(later));
    assert!(t.samples[2].position_covariance_km2.is_none());
}

#[test]
fn terrestrial_state_and_covariance_are_independent() {
    use crate::frames::Orientation;
    let db = db();
    db.execute_batch(include_str!("../environment.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','test','2025-01-02','t',2);
        INSERT INTO earth_orientation VALUES(60676,0.1,0.2,0.15,0,0,0,0,0,37),(60677,0.1,0.2,0.15,0,0,0,0,0,37);").unwrap();
    let inertial = parse::decode(&db, "oem", &fixture("oem")).unwrap().0[0].state;
    let mut orientation = Orientation::default();
    let transform = orientation.at(&db, START).unwrap();
    let expected = transform.state(inertial).unwrap();
    let original = [[1., 0., 0.], [0., 2., 0.], [0., 0., 3.]];
    let shifted = orientation
        .at(&db, START + 1000)
        .unwrap()
        .position_covariance(original);
    assert_ne!(transform.position_covariance(original), shifted);
    let (oem, used) =
        parse::decode(&db, "oem", &fixture("oem").replace("EME2000", "ITRF2000")).unwrap();
    assert!(used);
    assert_eq!(oem[0].state.v, expected.v);
    for state_frame in ["ITRF", "EME2000"] {
        for cov_frame in ["ITRF2014", "RTN", "EME2000"] {
            let mut raw = fixture("ocm").replace("EME2000", state_frame);
            add_cov(&mut raw);
            let raw = raw.replace(
                "COV_REF_FRAME = EME2000",
                &format!("COV_REF_FRAME = {cov_frame}"),
            );
            let (samples, used) = parse::decode(&db, "ocm", &raw).unwrap();
            let s = if state_frame == "ITRF" {
                expected
            } else {
                inertial
            };
            assert_eq!(used, state_frame == "ITRF" || cov_frame == "ITRF2014");
            assert_eq!(samples[0].state.r, s.r);
            let p = match cov_frame {
                "ITRF2014" => shifted,
                "RTN" => {
                    crate::covariance::position(s, crate::covariance::PositionFrame::Rtn, original)
                }
                _ => Some(original),
            };
            assert_eq!(samples[0].position_covariance_km2, p);
            assert!(samples[1].position_covariance_km2.is_none());
        }
    }
    db.execute("DELETE FROM earth_orientation WHERE mjd=60677", [])
        .unwrap();
    assert!(parse::decode(&db, "oem", &fixture("oem").replace("EME2000", "ECEF")).is_err());
}
