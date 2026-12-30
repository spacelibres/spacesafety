use super::*;
#[test]
fn temporary_labels_require_explicit_source_names() -> Result<()> {
    let (db, at) = fixture()?;
    assert!(target_review(&db, at, 2)?.spacebook_analyst_id.is_none());
    db.execute_batch(
        "CREATE TABLE sb_reference(norad_id INTEGER PRIMARY KEY, name);
        INSERT INTO sb_reference VALUES (85015,'UNKNOWN'),(42,'TBA - TO BE ASSIGNED'),
        (2,'2 - ANALYST sat'),(5,NULL),(6,'  '),(7,'null');",
    )?;
    let names = analyst_names(&db, [85015, 42, 2, 2, 5, 6, 7, 8]).unwrap();
    assert_eq!(
        names,
        BTreeMap::from([(2, true), (42, false), (85015, false)])
    );
    assert_eq!(target_review(&db, at, 2)?.spacebook_analyst_id, Some(true));
    Ok(())
}
#[test]
fn debris_requires_catalogue_and_group_evidence() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad,kind,intl);
 INSERT INTO ct_satcat VALUES(1,'DEB','1999-025A'),(2,'DEB','1999-025AA'),(3,'PAY','1999-025B'),(4,'DEB','1999-025C'),(5,'DEB','1993-036A'),(6,'DEB','1999-025'),(7,'DEB','1999-025F'),(8,'DEB','1999-025G');
 CREATE TABLE ct_fengyun(norad,intl);
 INSERT INTO ct_fengyun SELECT norad,intl FROM ct_satcat WHERE norad NOT IN (4,8);
 INSERT INTO ct_fengyun VALUES(4,'1999-025D'),(1,'1999-025A');")?;
    let leo = (1..=8)
        .filter(|n| *n != 7)
        .map(|id| (id, String::new()))
        .collect();
    let mut layers = EncounterLayers {
        cdm: None,
        socrates: None,
        local: None,
        matched: None,
    };
    let read =
        |layers: &EncounterLayers| debris::read(&db, &leo, &ParticipantCoverage::collect(layers));
    let list = read(&layers)?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].ids, [1, 2]);
    assert_eq!(list[0].participants, None);
    layers.cdm = Some(EncounterLayer {
        objects: 2,
        events: 1,
        ids: vec![1, 3],
    });
    let list = read(&layers)?;
    assert_eq!(list[0].participant_ids.as_deref(), Some([1].as_slice()));
    assert_eq!(list[0].shared, None);
    layers.socrates = Some(EncounterLayer {
        objects: 2,
        events: 1,
        ids: vec![1, 2],
    });
    let list = read(&layers)?;
    assert_eq!(list[0].participants, Some(2));
    assert_eq!(list[0].shared_ids.as_deref(), Some([1].as_slice()));
    Ok(())
}

#[test]
fn source_membership_is_not_pair_matching() -> Result<()> {
    use ParticipantGroup::*;
    let layer = |ids: Vec<u32>| {
        Some(EncounterLayer {
            events: 2,
            objects: ids.len(),
            ids,
        })
    };
    let mut layers = EncounterLayers {
        cdm: None,
        socrates: None,
        local: None,
        matched: None,
    };
    let none = ParticipantCoverage::collect(&layers);
    assert_eq!(none.ids(Distinct), None);
    assert!(ParticipantEpochs::collect(&none, |_| EpochAge::Recent, |_| None).is_none());
    layers.cdm = layer(vec![3, 1, 2, 1]);
    let one = ParticipantCoverage::collect(&layers);
    assert_eq!(one.ids(Distinct), Some(vec![1, 2, 3]));
    assert_eq!(one.ids(Shared), None);
    assert!(
        ParticipantEpochs::collect(&one, |_| EpochAge::Unavailable, |_| None)
            .unwrap()
            .shared_gaps()
            .is_none()
    );
    layers.matched = layer(vec![1, 2]);
    layers.socrates = layer(vec![]);
    let empty = ParticipantCoverage::collect(&layers);
    assert_eq!(empty.ids(Shared), Some(vec![]));
    assert_eq!(empty.triple, None);
    layers.socrates = layer(vec![1, 4, 5]);
    layers.local = layer(vec![1, 3, 4, 6]);
    let c = ParticipantCoverage::collect(&layers);
    assert_eq!(c.ids(Distinct), Some(vec![1, 2, 3, 4, 5, 6]));
    assert_eq!(c.ids(Shared), Some(vec![1, 3, 4]));
    assert_eq!(c.ids(Triple), Some(vec![1]));
    let p = ParticipantEpochs::collect(
        &c,
        |id| match id {
            1 | 5 => EpochAge::Recent,
            2 => EpochAge::Delayed,
            3 => EpochAge::Old,
            _ => EpochAge::Unavailable,
        },
        |_| Some(RecentProvider::SpaceTrackOnly),
    )
    .unwrap();
    assert_eq!(p.ids(EpochAge::Unavailable), &[4, 6]);
    assert_eq!(p.shared_gaps(), Some([3, 4].as_slice()));
    assert_eq!(
        serde_json::to_value(p)?,
        serde_json::json!({"recent":2,"recent_providers":{"celestrak_only":0,"multiple":0,"space_track_only":2,"spacebook_only":0},"over_24_to_72h":1,"over_72h":1,"unavailable":2,"shared_without_recent":2})
    );
    assert_eq!(
        serde_json::to_value(c)?,
        serde_json::json!({"sources":3,"distinct":6,"shared":3,"triple":1})
    );
    Ok(())
}

#[test]
fn target_before_ranking() -> Result<()> {
    let (db, at) = fixture()?;
    assert!(target_review(&db, at, 0).is_err());
    assert!(target_review(&db, at, 1_000_000_000).is_err());
    let missing = target_review(&db, at, 2)?;
    assert!(
        missing.cdm.is_none() && missing.local.is_none() && missing.socrates_within_1km.is_none()
    );
    db.execute_batch("CREATE TABLE source_fetches(source_id,finished_at,status);
    INSERT INTO source_fetches VALUES('public-socrates','2026-01-01T00:00:00Z','ok');
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    WITH RECURSIVE ids(n) AS (VALUES(11) UNION ALL SELECT n+1 FROM ids WHERE n<24)
    INSERT INTO socrates_event SELECT 1,n,'2026-01-02T10:00:00Z',0.02,4 FROM ids;
    INSERT INTO socrates_event VALUES(5,2,'2026-01-02T10:01:00Z',0.9,5),(4,99,'2026-01-02T12:00:00Z',0.1,5);
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES(1,2,5,'2026-01-02T10:00:00Z',0.2,'2026-01-01T12:00:00Z',0.01,0),
    (2,5,2,'2026-01-02T10:02:00Z',0.3,'2026-01-01T16:00:00Z',NULL,0);
    CREATE TABLE space_track_tip(norad_id,msg_epoch,decay_epoch,window_min);
    INSERT INTO space_track_tip VALUES (2,'2026-01-01T01:00:00Z','2026-01-02T11:01:00Z',60),
    (2,'2026-01-01T02:00:00Z','2026-01-02T10:01:00Z',30);
    PRAGMA query_only=ON;")?;
    let report = read(&db, at)?;
    let row = &report.tip.as_ref().unwrap()[0];
    assert!(row.related() && row.local.is_none());
    assert_eq!(row.socrates.as_ref().unwrap().after_prediction, Some(0));
    assert_eq!(row.cdm.as_ref().unwrap().after_prediction, Some(1));
    assert_eq!(row.previous.as_ref().unwrap().delta_seconds, -3600);
    assert_eq!(
        serde_json::to_value(row)?,
        serde_json::to_value(&target_review(&db, at, 2)?.tip.unwrap()[0])?
    );
    let global = report.socrates_within_1km.unwrap();
    assert_eq!(global.events, 15);
    let all = encounter_layer(&db, at, LayerSource::Socrates)?.unwrap();
    assert_eq!((all.events, all.objects), (15, 17));
    let coverage = ParticipantCoverage::read(&db, at)?;
    assert_eq!(coverage.distinct, Some(17));
    assert!(report.participant_epochs.is_none());
    assert!(report.participant_positions.is_none());
    assert_eq!(coverage.ids(ParticipantGroup::Shared), Some(vec![2, 5]));
    assert_eq!(coverage.triple, None);
    assert_eq!(
        serde_json::to_value(&coverage)?,
        serde_json::to_value(&report.participant_coverage)?
    );
    assert!(all.ids.contains(&2) && all.ids.contains(&5) && !all.ids.contains(&99));
    let matches = encounter_layer(&db, at, LayerSource::Matched)?.unwrap();
    assert_eq!((matches.events, matches.ids), (1, vec![2, 5]));
    assert!(serde_json::to_value(all)?.get("ids").is_none());
    assert_eq!(
        (
            global.fit_coverage.unavailable,
            global.fit_coverage.unlisted
        ),
        (12, 3)
    );
    assert!(!global.shortlist.iter().any(|e| e.ids.contains(&2)));
    let one = target_review(&db, at, 2)?;
    assert_eq!(one.alert_clocks.socrates.state, SyncState::Stale);
    assert_eq!(one.socrates_within_1km.unwrap().events, 1);
    let c = one.cdm.unwrap();
    assert_eq!(c.events, 1);
    let e = &c.shortlist[0];
    assert_eq!((e.reports, e.pc, e.miss_km), (2, None, Some(0.3)));
    assert_eq!(e.matching_screen.as_ref().unwrap().miss_km, 0.9);
    assert_eq!(e.cross_check.gaps.len(), 3);
    assert!(e.cross_check.gaps.values().all(|g| *g == Gap::Missing));
    assert_eq!(
        target_review(&db, at, 4)?
            .socrates_within_1km
            .unwrap()
            .events,
        0
    );
    Ok(())
}
#[test]
fn keeptrack_republication_overlap() -> Result<()> {
    let (db, ms) = fixture()?;
    assert!(read(&db, ms)?.keeptrack_summary.is_none());
    db.execute_batch(
        "CREATE TABLE keeptrack_conjunction(sat1_norad,sat2_norad,tca,min_range_km,fetched_at);
    INSERT INTO keeptrack_conjunction VALUES
    (1,2,'2026-01-02T01:00:00Z',7,NULL),
    (2,1,'2026-01-02T02:00:00+01:00',7,NULL),
    (1,3,'2026-01-05T00:00:00Z',1,NULL),
    (1,4,'2026-01-05T00:00:01Z',1,NULL),
    (1,5,'2026-01-02T00:00:00Z',1,NULL),
    (1,6,'bad',1,NULL),(2,2,'2026-01-02T01:00:00Z',1,NULL),
    (3,4,'2026-01-02T01:00:00Z',1,NULL);
    UPDATE keeptrack_conjunction SET fetched_at='2026-01-01T00:00:00Z';",
    )?;
    let k = read(&db, ms)?.keeptrack_summary.unwrap();
    assert!(!k.stale && k.matched.is_none() && k.unmatched.is_none());
    assert_eq!(k.events, 2);
    db.execute_batch("CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES(2,1,'2026-01-02T01:10:00Z',7,2),(1,2,'2026-01-02T01:09:59Z',7,2),(3,1,'2026-01-04T23:49:59Z',0.4,2);
    CREATE TABLE public_sync(feed,received);
    INSERT INTO public_sync VALUES('socrates',strftime('%s','2026-01-01T23:00:00Z')*1000);
    UPDATE keeptrack_conjunction SET fetched_at='2025-12-31T23:59:59Z';")?;
    let r = read(&db, ms)?;
    let k = r.keeptrack_summary.unwrap();
    assert!(k.stale);
    assert_eq!((k.matched, k.unmatched), (Some(1), Some(1)));
    assert_eq!(k.unmatched_ids, [1, 3]);
    assert!(serde_json::to_value(&k)?.get("unmatched_ids").is_none());
    assert_eq!(r.participant_coverage.sources, 1);
    db.execute_batch("UPDATE keeptrack_conjunction SET fetched_at='2026-01-02T00:00:01Z'")?;
    assert!(read(&db, ms)?.keeptrack_summary.is_none());
    Ok(())
}
#[test]
fn single_orbit_comparison_without_encounters() -> Result<()> {
    let (db, at) = fixture()?;
    let read = || OrbitComparison::read(&db, at, 1);
    assert!(OrbitComparison::read(&db, at, 0).is_err());
    assert!(OrbitComparison::read(&db, -1, 1).is_err());
    assert_eq!(read()?.gaps.len(), 4);
    db.execute_batch("CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp VALUES(1,'2020-001A','2026-01-02T00:00:00Z',15.1,0.0001,90.,0.,0.,90.,0,0.);
    CREATE TABLE sb_omm AS SELECT * FROM ct_gp;
    CREATE TABLE ct_supgp AS SELECT 'supgp-test' feed,* FROM ct_gp;")?;
    let one = target_review(&db, at, 1)?.orbit_comparison;
    assert_eq!(one.groups.len(), 1);
    assert_eq!(one.groups[0].sources, ["CelesTrak", "Spacebook", "SupGP"]);
    assert!(one.max_separation_km.is_none());
    db.execute_batch("UPDATE sb_omm SET anomaly=91;UPDATE ct_supgp SET anomaly=92;")?;
    let three = read()?;
    assert_eq!(three.differences.len(), 3);
    assert_eq!(three.differences[1].groups, [0, 2]);
    assert_eq!(
        three.max_separation_km,
        Some(three.differences[1].separation_km)
    );
    assert!((230.0..260.0).contains(&three.max_separation_km.unwrap()));
    let json = serde_json::to_string(&three)?;
    assert!(!json.contains("position_km") && !json.contains("anomaly"));
    db.execute_batch("UPDATE sb_omm SET intl='2020-002B';UPDATE ct_gp SET epoch='2025-12-26T00:00:00Z';UPDATE ct_supgp SET epoch='2025-12-31T23:59:59Z'")?;
    let one = read()?;
    assert_eq!(one.gaps["Spacebook"].reason, Gap::Identity);
    assert_eq!(one.gaps["SupGP"].reason, Gap::StaleOperator);
    assert_eq!(one.groups.len(), 1);
    db.execute_batch("UPDATE ct_gp SET epoch='2025-12-25T23:59:59Z';UPDATE sb_omm SET intl='2020-001A',epoch='2026-01-02T00:00:01Z'")?;
    let none = read()?;
    assert_eq!(none.gaps["CelesTrak"].reason, Gap::Limit);
    assert_eq!(none.gaps["Spacebook"].reason, Gap::Future);
    assert!(none.groups.is_empty());
    Ok(())
}
#[test]
fn global_positions_recompute_fresh_pairs_without_encounters() -> Result<()> {
    let (db, ms) = fixture()?;
    assert!(LeoPositions::read(&db, ms).is_err());
    db.execute_batch("CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp SELECT norad,intl,'2026-01-01T00:00:00Z',15.1,0.0001,90.,0.,0.,90.,0,0. FROM ct_satcat;
    CREATE TABLE sb_omm AS SELECT * FROM ct_gp;
    UPDATE sb_omm SET anomaly=91 WHERE norad=1;
    CREATE TABLE ct_supgp AS SELECT 'supgp-test' feed,* FROM ct_gp WHERE norad=1;
    UPDATE ct_supgp SET anomaly=92;
    UPDATE ct_gp SET epoch='2025-12-31T23:59:59Z' WHERE norad=1;
    UPDATE ct_gp SET epoch='2026-01-02T00:00:01Z' WHERE norad=5;
    UPDATE sb_omm SET intl='2020-004A' WHERE norad=5;")?;
    let scan = LeoPositions::read(&db, ms)?;
    assert_eq!(scan.objects, 3);
    for p in [&scan.all, &scan.recent] {
        assert_eq!(p.compared_ids(), &[1]);
        assert_eq!(p.one_fit_ids(), &[2]);
        assert_eq!(p.unavailable_ids(), &[5]);
        assert_eq!(p.largest.len(), 1);
    }
    assert_eq!(
        scan.recent.largest[0].sources,
        [vec!["Spacebook"], vec!["SupGP"]]
    );
    assert_eq!(
        scan.all.largest[0].sources,
        [vec!["CelesTrak"], vec!["SupGP"]]
    );
    assert_eq!(scan.all.as_of, scan.recent.as_of);
    assert!(!serde_json::to_string(&scan)?.contains("_ids"));
    Ok(())
}
#[test]
fn participant_positions_rank_distinct_fits_at_one_instant() -> Result<()> {
    let (db, ms) = fixture()?;
    db.execute_batch("CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);")?;
    for id in 10..25 {
        db.execute("INSERT INTO ct_satcat VALUES(?1,'X','DEB','EA','ORB',NULL,400,410,printf('2020-%03dA',?1))",[id])?;
        db.execute("INSERT INTO ct_gp SELECT norad,intl,'2026-01-01T23:00:00Z',15.1,0.0001,90.,0.,0.,90.,0,0. FROM ct_satcat WHERE norad=?1",[id])?;
        db.execute("INSERT INTO space_track_cdm_public VALUES(?1,1,?1,'2026-01-02T01:00:00Z',0.1,NULL,NULL,0)",[id])?;
    }
    db.execute_batch(
        "CREATE TABLE sb_omm AS SELECT * FROM ct_gp;
        UPDATE sb_omm SET anomaly=91 WHERE norad BETWEEN 11 AND 22;
        UPDATE sb_omm SET intl='2020-099A' WHERE norad=23;
        UPDATE sb_omm SET epoch='2026-01-02T00:00:01Z' WHERE norad=24;
        CREATE TABLE ct_supgp AS SELECT 'supgp-test' feed,* FROM ct_gp WHERE norad=22;
        UPDATE ct_supgp SET anomaly=92;",
    )?;
    let report = read(&db, ms)?;
    let p = report.participant_positions.unwrap();
    assert_eq!(p.as_of, report.as_of);
    assert_eq!(p.compared, 12);
    assert_eq!(p.one_fit_ids(), &[10, 23, 24]);
    assert_eq!(p.unavailable_ids(), &[1]);
    assert_eq!(p.largest.len(), 10);
    assert_eq!(p.largest[0].norad, 22);
    assert_eq!(p.largest[0].sources[1], ["SupGP"]);
    assert_eq!(p.largest[1].norad, 11);
    assert_eq!(p.largest[9].norad, 19);
    for peak in &p.largest {
        let one = OrbitComparison::read(&db, ms, peak.norad)?;
        assert_eq!(Some(peak.separation_km), one.max_separation_km);
    }
    let json = serde_json::to_string(&p)?;
    assert!(!json.contains("_ids") && !json.contains("position_km"));
    Ok(())
}
#[test]
fn participant_age_windows() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp VALUES
    (1,'2020-001A','2026-01-01T00:00:00Z',15.1,0.0001,90.,0.,0.,90.,0,0.),
    (2,'2020-002A','2025-12-30T00:00:00Z',15.1,0.0001,90.,180.,0.,90.,0,0.),
    (5,'2020-005A','2025-12-29T23:59:59Z',15.1,0.0001,90.,180.,0.,90.,0,0.),
    (99,'','2026-01-02T00:00:01Z',15.1,0.0001,90.,180.,0.,90.,0,0.);
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES
    (1,1,2,'2026-01-02T01:00:00Z',0.1,NULL,NULL,0),(2,5,99,'2026-01-02T01:00:00Z',0.1,NULL,NULL,0);")?;
    let p = read(&db, at)?.participant_epochs.unwrap();
    assert_eq!(p.ids(EpochAge::Recent), &[1]);
    assert_eq!(p.ids(EpochAge::Delayed), &[2]);
    assert_eq!(p.ids(EpochAge::Old), &[5]);
    assert_eq!(p.ids(EpochAge::Unavailable), &[99]);
    db.execute_batch(
        "CREATE TABLE ct_supgp AS SELECT 'supgp-css' feed,* FROM ct_gp WHERE norad=5;
        UPDATE ct_supgp SET epoch='2026-01-02T00:00:00Z'",
    )?;
    let p = read(&db, at)?.participant_epochs.unwrap();
    assert_eq!(p.ids(EpochAge::Recent), &[1, 5]);
    assert_eq!(p.provider_ids(RecentProvider::CelesTrakOnly), &[1, 5]);
    db.execute_batch(
        "CREATE TABLE sb_omm AS SELECT * FROM ct_gp WHERE norad IN (1,99);
    UPDATE sb_omm SET epoch='2026-01-02T00:00:00Z';
    INSERT INTO sb_omm SELECT * FROM sb_omm WHERE norad=1;",
    )?;
    let p = read(&db, at)?.participant_epochs.unwrap();
    assert_eq!(p.provider_ids(RecentProvider::Multiple), &[1]);
    assert_eq!(p.provider_ids(RecentProvider::SpacebookOnly), &[99]);
    assert_eq!(p.provider_ids(RecentProvider::CelesTrakOnly), &[5]);
    assert_eq!(p.recent, 3);
    assert_eq!(p.over_72h, 0);
    Ok(())
}
#[test]
fn target_checks_are_source_consistent_and_ranked_after_filtering() -> Result<()> {
    let (mut db, at) = fixture()?;
    let now = Time::from_timestamp_millis(at).unwrap();
    db.execute_batch("CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp VALUES
      (1,'2020-001A','2026-01-02T00:00:00Z',15.1,0.0001,90.,0.,0.,90.,0,0.),
      (2,'2020-002A','2026-01-02T00:00:00Z',15.1,0.0001,90.,180.,0.,90.,0,0.);
    CREATE TABLE sb_omm AS SELECT * FROM ct_gp;
    CREATE TABLE ct_supgp AS SELECT 'test' feed,* FROM ct_gp;
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES(2,1,'2026-01-02T00:00:01Z',0.3,5);")?;
    let batch = sweep::Batch {
        start: now,
        until: now + Duration::hours(1),
        updated: None,
        coverage: sweep::Coverage {
            total: 3,
            screened: 3,
            celestrak: 3,
            ..Default::default()
        },
        cdm_available: false,
        socrates_available: false,
        events: (0..12)
            .map(|i| sweep::Approach {
                ids: if i == 11 { [1, 2] } else { [1, 5] },
                epochs: [now; 2],
                sources: ["ct_gp".into(), "ct_gp".into()],
                tca: now + Duration::seconds(12 - i),
                miss_km: 0.05 * (i + 1) as f64,
                speed_km_s: 2.,
                altitude_km: 410.,
                cdm: false,
                socrates: false,
            })
            .collect(),
    };
    batch.save(&mut db)?;
    let target = target_review(&db, at, 2)?;
    let public = target.socrates_within_1km.unwrap();
    assert_eq!(
        (
            public.fit_coverage.single,
            public.fit_coverage.multiple,
            public.fit_coverage.unlisted
        ),
        (1, 0, 0)
    );
    for event in [&public.shortlist[0], public.earliest.as_ref().unwrap()] {
        assert_eq!(event.cross_check.estimates.len(), 1);
        assert_eq!(
            event.cross_check.estimates[0].sources,
            ["CelesTrak", "Spacebook"]
        );
    }
    let local = target.local.unwrap();
    assert_eq!((local.events.len(), local.checks.len()), (1, 1));
    assert_eq!(local.checks[0].ids, [1, 2]);
    assert_eq!(local.checks[0].tca, local.events[0].tca);
    assert_eq!(
        local.checks[0].check.estimates[0].sources,
        ["CelesTrak", "Spacebook", "SupGP"]
    );
    let other = target_review(&db, at, 5)?.local.unwrap();
    assert_eq!((other.events.len(), other.checks.len()), (11, 10));
    db.execute_batch("UPDATE sb_omm SET intl='2020-002B' WHERE norad=2")?;
    let changed = target_review(&db, at, 2)?.socrates_within_1km.unwrap();
    assert_eq!(
        changed.shortlist[0].cross_check.gaps["Spacebook"],
        Gap::Identity
    );
    Ok(())
}
fn fixture() -> Result<(Connection, i64)> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
    INSERT INTO ct_satcat VALUES
     (1,'A','PAY','EA','ORB',NULL,390,410,'2020-001A'),
     (2,'B','DEB','EA','ORB',NULL,800,810,'2020-002A'),
     (3,'C','R/B','EA','ORB',NULL,1999,2000,'2020-003A'),
     (4,'D','PAY','EA','ORB','2023',500,505,'2020-004A'),
     (5,'E','R/B','EA','ORB',NULL,200,1999,'2020-005A');")?;
    Ok((
        db,
        "2026-01-02T00:00:00Z".parse::<Time>()?.timestamp_millis(),
    ))
}
#[test]
fn full_layers_match_after_revision_and_window_filter() -> Result<()> {
    let (db, at) = fixture()?;
    assert!(encounter_layer(&db, at, LayerSource::Matched)?.is_none());
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES (1,1,2,'2026-01-02T01:00:00Z',0.4,NULL,NULL,0),(2,2,1,'2026-01-02T02:00:00Z',0.2,NULL,NULL,0),(3,1,5,'2026-01-02T00:00:00Z',0.3,NULL,NULL,0);
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES (2,1,'2026-01-02T01:10:00Z',1,1),(1,2,'2026-01-02T02:10:01Z',0.6,2),(1,2,'2026-01-02T02:00:00Z',1.1,2),(1,5,'2026-01-02T00:03:00Z',0.7,3);")?;
    let layers = read(&db, at)?.encounter_layers;
    let c = layers.cdm.unwrap();
    assert_eq!((c.events, c.objects), (2, 2));
    assert_eq!(layers.matched.unwrap().events, 1);
    db.execute_batch("DELETE FROM socrates_event WHERE tca='2026-01-02T01:10:00Z'")?;
    assert_eq!(
        encounter_layer(&db, at, LayerSource::Matched)?
            .unwrap()
            .events,
        0
    );
    Ok(())
}
#[test]
fn provider_filters_match_population_and_do_not_double_count() -> Result<()> {
    use RecentProvider::*;
    let (db, at) = fixture()?;
    assert!(read(&db, at)?.population.recent_providers.is_none());
    assert!(band_by_provider(&db, 400, at, Multiple).is_err());
    db.execute_batch(
        "CREATE TABLE ct_gp(norad,epoch);
        INSERT INTO ct_gp VALUES (1,'2026-01-01T00:00:00Z'),(1,'2026-01-01T01:00:00Z'),
        (2,'2026-01-02T00:00:01Z'),(5,'2026-01-01T22:00:00Z'),
        (4,'2026-01-01T22:00:00Z'),(99,'2026-01-01T22:00:00Z');
        CREATE TABLE space_track_omm(norad_id,epoch);
        INSERT INTO space_track_omm VALUES (2,'2026-01-01T00:00:00Z'),(5,'bad');
        CREATE TABLE sb_omm(norad,epoch);
        INSERT INTO sb_omm VALUES (1,'2025-12-31T23:59:59Z'),(5,'2026-01-01T22:00:00Z');",
    )?;
    let gp = coverage(&db, assessment_time(at)?)?;
    assert_eq!(gp.provider(1, true), Some(CelesTrakOnly));
    assert_eq!(gp.provider(2, true), Some(Multiple));
    assert_eq!(gp.provider(3, true), Some(CelesTrakOnly));
    let report = read(&db, at)?;
    let p = report.population.recent_providers.unwrap();
    assert_eq!(
        p,
        RecentProviders {
            celestrak_only: 1,
            space_track_only: 1,
            spacebook_only: 0,
            multiple: 1
        }
    );
    assert_eq!(band_by_provider(&db, 400, at, CelesTrakOnly)?, [1]);
    assert_eq!(band_by_provider(&db, 800, at, SpaceTrackOnly)?, [2]);
    assert!(band_by_provider(&db, 800, at + 1, SpaceTrackOnly)?.is_empty());
    assert_eq!(band_by_provider(&db, 1000, at, Multiple)?, [5]);
    assert!(band_by_provider(&db, 1001, at, Multiple).is_err());
    for b in report.bands {
        let c = b.recent_providers.unwrap();
        assert_eq!(
            Some(c.celestrak_only + c.space_track_only + c.spacebook_only + c.multiple),
            b.recent_including_supgp
        );
    }
    db.execute("DELETE FROM ct_gp WHERE norad=5", [])?;
    assert_eq!(band_by_provider(&db, 1000, at, SpacebookOnly)?, [5]);
    Ok(())
}

#[test]
fn epoch_age_partitions() -> Result<()> {
    use EpochAge::*;
    let (db, at) = fixture()?;
    assert!(band_by_age(&db, 400, at, Unavailable).is_err());
    db.execute_batch("CREATE TABLE ct_gp(norad,epoch);
    INSERT INTO ct_gp VALUES (1,'2025-12-28T00:00:00Z'),(2,'2025-12-30T00:00:00Z'),(5,'bad');
    CREATE TABLE sb_omm(norad,epoch);
    INSERT INTO sb_omm VALUES(1,'2026-01-01T00:00:00Z'),(2,'2025-12-29T23:59:59Z'),(5,'2026-01-02T00:00:01Z');")?;
    assert_eq!(band_by_age(&db, 400, at, Recent)?, [1]);
    assert_eq!(band_by_age(&db, 800, at, Delayed)?, [2]);
    assert_eq!(band_by_age(&db, 1000, at, Unavailable)?, [5]);
    assert_eq!(band_by_age(&db, 800, at + 1, Old)?, [2]);
    let p = read(&db, at)?.population;
    let g = p.epoch_gaps.unwrap();
    assert_eq!(
        (
            p.recent_including_supgp,
            g.over_24_to_72h,
            g.over_72h,
            g.unavailable
        ),
        (Some(1), 1, 0, 1)
    );
    Ok(())
}
#[test]
fn band_boundaries_and_absence() -> Result<()> {
    let (db, at) = fixture()?;
    assert!(band_members(&db, 1999).is_err() && band_members(&db, 2000).is_err());
    assert_eq!(band_members(&db, 400)?, [1]);
    assert_eq!(band_members(&db, 800)?, [2]);
    assert_eq!(band_members(&db, 1000)?, [5]);
    assert!(band_members(&db, 1900)?.is_empty());
    let a = read(&db, at)?;
    assert!(a.bands.iter().all(|b| b.recent_including_supgp.is_none()));
    for b in a.bands {
        assert_eq!(b.objects, band_members(&db, b.lower_km)?.len())
    }
    Ok(())
}
#[test]
fn population_and_evidence() -> Result<()> {
    let (db, at) = fixture()?;
    let a = read(&db, at)?;
    assert_eq!(a.population.objects, 3);
    assert_eq!(a.bands[4].payloads, 1);
    assert_eq!(a.bands[8].debris, 1);
    assert_eq!(a.bands[10].rocket_bodies, 1);
    assert!(a.population.recent_elements.is_none() && a.cdm.is_none() && a.tip.is_none());
    db.execute_batch("CREATE TABLE sb_omm(norad,epoch); CREATE TABLE ct_gp(norad,epoch);
      INSERT INTO sb_omm VALUES (1,'2026-01-01T00:00:00Z'),(2,'2026-01-02T00:00:01Z'),(5,'2025-12-31T23:59:59Z');
      INSERT INTO ct_gp VALUES(1,'2026-01-01T01:00:00Z');
      CREATE TABLE discos_objects(norad_id,cospar_id);
      INSERT INTO discos_objects VALUES(1,'2020-001A'),(2,'2021-002A'),(5,NULL);
      PRAGMA query_only=ON;")?;
    let a = read(&db, at)?;
    assert_eq!(a.population.recent_elements, Some(1));
    let d = &a.identities["discos-objects"];
    assert_eq!((d.matched, d.conflict, d.unresolved), (1, 1, 1));
    Ok(())
}
#[test]
fn confirmation_and_issue_are_separate() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE source_fetches(source_id,finished_at,status);
    INSERT INTO source_fetches VALUES ('space-track-cdm-public','2026-01-01T21:00:00Z','ok'),('space-track-cdm-public','2026-01-04T00:00:00Z','ok'),('space-track-cdm-public','2026-01-01T23:59:00Z','failed'),('public-socrates','2026-01-01T23:00:00Z','unchanged');
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public(created) VALUES('2025-12-31T00:00:00Z'),('2026-02-01T00:00:00Z'),('invalid');")?;
    let clocks = read(&db, at)?.alert_clocks;
    assert_eq!(clocks.cdm.state, SyncState::Current);
    assert_eq!(
        clocks.cdm.latest_issued,
        Some("2025-12-31T00:00:00Z".parse()?)
    );
    assert_eq!(clocks.tip.state, SyncState::Unconfirmed);
    assert_eq!(clocks.socrates.state, SyncState::Current);
    assert_eq!(read(&db, at + 1)?.alert_clocks.cdm.state, SyncState::Stale);
    Ok(())
}
#[test]
fn encounter_kinds_before_shortlist() -> Result<()> {
    use ObjectKind::*;
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES(1,3,'2026-01-02T02:30:00Z',0.3,2),(1,99,'2026-01-02T02:30:00Z',0.7,2),(2,1,'2026-01-02T02:30:00Z',0.5,8),(1,2,'2026-01-02T02:30:01Z',0.5,8);
    WITH RECURSIVE n(x) AS (VALUES(10) UNION ALL SELECT x+1 FROM n WHERE x<22)
    INSERT INTO socrates_event SELECT x,2,'2026-01-02T04:00:00Z',0.6,3 FROM n;")?;
    let v = read(&db, at)?.socrates_within_1km.unwrap();
    assert_eq!((v.shortlist.len(), v.events), (12, 16));
    assert_eq!(v.shortlist[0].kinds, [Payload, RocketBody]);
    assert_eq!(
        v.by_kind
            .iter()
            .map(|g| (g.kinds, g.events))
            .collect::<Vec<_>>(),
        vec![
            ([Payload, Debris], 1),
            ([Payload, RocketBody], 1),
            ([Payload, Unknown], 1),
            ([Debris, Unknown], 13)
        ]
    );
    assert_eq!(
        encounters::groups([[Payload, Debris], [Debris, Payload]].into_iter())[0].events,
        2
    );
    Ok(())
}
#[test]
fn cdm_window_gaps_precede_truncation_and_follow_time() -> Result<()> {
    let (db, at) = fixture()?;
    assert!(read(&db, at)?.cdm_windows.is_none());
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
 INSERT INTO space_track_cdm_public VALUES
 (1,1,2,'2026-01-02T00:01:00Z',1,'2026-01-01T21:00:00Z',NULL,0),
 (2,2,1,'2026-01-02T00:02:00Z',1,'2026-01-01T23:00:00Z',0,0),
 (3,1,5,'2026-01-02T06:00:00Z',1,'2026-01-01T00:00:00Z',NULL,0),
 (4,2,5,'2026-01-02T06:00:00.001Z',1,NULL,0,0),
 (5,1,2,'2026-01-03T00:00:00Z',1,'2026-01-01T23:00:00Z',0,0),
 (6,2,9,'2026-01-03T00:00:00.001Z',1,NULL,NULL,0);
 WITH RECURSIVE seq(n) AS (VALUES(10) UNION ALL SELECT n+1 FROM seq WHERE n<110)
 INSERT INTO space_track_cdm_public SELECT n,1,n,'2026-01-02T12:00:00Z',1,'2026-01-01T23:00:00Z',0.1,1 FROM seq;")?;
    let r = read(&db, at)?;
    let events = r.cdm.as_ref().unwrap();
    assert_eq!(events.shortlist.len(), 100);
    let all = r.cdm_windows.unwrap();
    assert_eq!(all.within_6h.events, 2);
    assert_eq!(all.within_24h.events, 105);
    assert_eq!(all.within_24h.events, events.within_24h);
    assert_eq!(all.within_6h.ids, [1, 2, 5]);
    assert_eq!(all.gaps_24h.events, 105);
    assert_eq!(all.without_pc_24h, 1);
    assert_eq!(all.unconfirmed_or_old_message_24h, 2);
    assert_eq!(all.next_gap.unwrap().pc, Some(0.));
    let (objects, classes) = inventory(&db, |_, _, _, _| {})?;
    let now = assessment_time(at)?;
    let events = ranked(
        &db,
        &classes,
        &objects,
        now,
        now + Duration::days(3),
        true,
        None,
    )?
    .unwrap();
    let w = CdmWindows::collect(&events, now, |id| {
        if id == 5 {
            EpochAge::Delayed
        } else {
            EpochAge::Recent
        }
    });
    assert_eq!(w.gaps_24h.events, 2);
    assert_eq!(w.gaps_24h.ids, [1, 5, 2]);
    let e = w.next_gap.unwrap();
    assert_eq!(e.ids, [1, 5]);
    assert!(e.message_gap && e.pc.is_none());
    assert_eq!(e.recent_epochs, [true, false]);
    Ok(())
}

#[test]
fn revisions_do_not_inflate_or_revive_events() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES
    (1,1,2,'2026-01-02T00:10:00Z',0.02,'2026-01-01T02:00:00Z',0.9,1),
    (2,2,1,'2026-01-02T00:10:01Z',0.5,'2026-01-01T03:00:00Z',0.0002,0),
    (3,2,1,'2026-01-02T01:51:00Z',0.1,'2026-01-01T02:00:00Z',NULL,1),
    (4,1,5,'2026-01-05T00:00:00Z',NULL,NULL,0.1,0),
    (5,1,3,'2026-01-05T00:00:00.001Z',NULL,NULL,0.9,0),
    (6,1,4,'2026-01-02T00:00:10Z',1,'2026-01-01T02:00:00Z',0.3,0),
    (7,4,1,'2026-01-02T00:00:00Z',1,'2026-01-01T03:00:00Z',0.3,0),
    (8,3,4,'2026-01-02T09:00:00Z',NULL,NULL,1,1);
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES(2,1,'2026-01-02T00:10:00Z',0.6,8),(2,1,'2026-01-02T00:50:00Z',0.1,0.2);")?;
    let report = read(&db, at)?;
    let c = report.cdm.unwrap();
    assert_eq!(
        (c.events, c.pairs, c.emergency_events, c.without_pc),
        (3, 2, 1, 1)
    );
    assert_eq!(c.by_kind.iter().map(|g| g.events).sum::<usize>(), 3);
    assert!(c.shortlist[0].pc.is_none());
    let updated = c.shortlist.iter().find(|x| x.reports == 2).unwrap();
    assert_eq!(updated.pc, Some(0.0002));
    assert_eq!(updated.previous.as_ref().unwrap().pc, Some(0.9));
    assert_eq!(c.within_24h, 2);
    assert_eq!(c.earliest.unwrap().pc, Some(0.0002));
    assert_eq!(updated.matching_screen.as_ref().unwrap().miss_km, 0.6);
    let s = report.socrates_within_1km.unwrap();
    assert_eq!(s.events, 1);
    assert_eq!(s.shortlist[0].pc, None);
    Ok(())
}
#[test]
fn compare_all_screens_before_truncating() -> Result<()> {
    use ScreenStatus::*;
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    WITH RECURSIVE ids(n) AS (VALUES(10) UNION ALL SELECT n+1 FROM ids WHERE n<109)
    INSERT INTO space_track_cdm_public SELECT n,1,n,'2026-01-02T12:00:00Z',0.1,NULL,0.01,0 FROM ids;
    INSERT INTO space_track_cdm_public VALUES
    (110,110,1,'2026-01-02T13:00:00Z',0.2,NULL,NULL,0),
    (111,2,111,'2026-01-02T14:00:00Z',0.1,NULL,NULL,0);
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);")?;
    assert!(read(&db, at)?.cdm.unwrap().screen_counts.is_none());
    db.execute_batch(
        "CREATE TABLE source_fetches(source_id,finished_at,status);
    INSERT INTO source_fetches VALUES('public-socrates','2026-01-01T23:55:00Z','ok');",
    )?;
    assert_eq!(
        read(&db, at)?.cdm.unwrap().screen_counts.unwrap()[&Neither],
        102
    );
    db.execute_batch(
        "INSERT INTO socrates_event VALUES
        (110,1,'2026-01-02T13:10:00Z',1,1),
        (1,110,'2026-01-02T13:00:01Z',1.1,4),
        (10,1,'2026-01-02T11:50:00Z',0.1,0.99),
        (10,1,'2026-01-02T11:50:00Z',0.1,0.99),
        (1,11,'2026-01-02T12:10:00.001Z',0.1,1),
        (12,112,'2026-01-05T00:00:00Z',3,2),
        (2,111,'2026-01-02T00:00:00Z',0.1,2),
        (111,2,'2026-01-05T00:00:00.001Z',0.1,2),
        (111,111,'2026-01-02T13:00:00Z',0.1,2);",
    )?;
    let report = read(&db, at)?;
    let c = report.cdm.unwrap();
    let counts = c.screen_counts.unwrap();
    assert_eq!(c.shortlist.len(), 100);
    let preview = scene_preview(&db, at)?;
    assert_eq!(preview.marker_source, Some(MarkerSource::Cdm));
    assert_eq!(
        preview.marker_pairs,
        c.shortlist.iter().map(|v| v.ids).collect::<Vec<_>>()
    );
    let badge = preview.cdm.unwrap();
    assert_eq!((badge.within_24h, badge.events), (c.within_24h, c.events));
    assert_eq!(counts.values().sum::<usize>(), c.events);
    assert_eq!(ScreenStatus::ALL.map(|s| counts[&s]), [1, 1, 1, 1, 97, 1]);
    assert_eq!(
        report.encounter_layers.matched.unwrap().events,
        counts[&Matched]
    );
    assert_eq!(
        encounter_layer(&db, at, LayerSource::Matched)?.unwrap().ids,
        vec![1, 110]
    );
    let one = target_review(&db, at, 110)?.cdm.unwrap();
    assert_eq!(one.screen_counts.unwrap()[&Matched], 1);
    assert_eq!(one.earliest.unwrap().matching_screen.unwrap().miss_km, 1.);
    assert_eq!(
        one.shortlist[0].screen_evidence.as_ref().unwrap().status,
        Matched
    );
    let other = target_review(&db, at, 12)?.cdm.unwrap();
    assert_eq!(other.screen_counts.unwrap()[&Separate], 1);
    let raw = target_review(&db, at, 10)?.cdm.unwrap();
    assert_eq!(raw.screen_counts.unwrap()[&NotRetained], 1);
    assert_eq!(
        raw.shortlist[0]
            .matching_screen
            .as_ref()
            .unwrap()
            .speed_km_s,
        Some(0.99)
    );
    Ok(())
}
#[test]
fn preview_avoids_unrelated_feeds() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE ct_gp(broken);CREATE TABLE space_track_tip(broken);
    CREATE TABLE socrates_event(broken);
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);")?;
    assert!(scene_preview(&db, at)?.cdm.is_none());
    db.execute_batch(
        "CREATE TABLE source_fetches(source_id,finished_at,status);
    INSERT INTO source_fetches VALUES('space-track-cdm-public','2026-01-01T20:00:00Z','ok');",
    )?;
    let empty = scene_preview(&db, at)?;
    assert!(empty.tip.is_none() && empty.tip_clock.is_none());
    assert_eq!(empty.cdm.unwrap().events, 0);
    assert_eq!(empty.cdm_clock.state, SyncState::Stale);
    db.execute_batch(
        "INSERT INTO space_track_cdm_public VALUES
    (1,2,1,'2026-01-03T00:00:00Z',0.1,'2026-01-01T20:00:00Z',0.1,0),
    (2,1,2,'2026-01-03T00:00:01Z',0.1,'2026-01-01T21:00:00Z',0.1,0),
    (3,1,5,'2026-01-02T12:00:00Z',0.1,'2026-01-02T00:00:01Z',0.1,0);",
    )?;
    let p = scene_preview(&db, at)?;
    assert_eq!(p.marker_pairs, vec![[1, 2]]);
    let c = p.cdm.unwrap();
    assert_eq!((c.within_24h, c.events), (0, 1));
    assert_eq!(c.next_tca.unwrap().timestamp_millis(), at + DAY + 1000);
    Ok(())
}
#[test]
fn solar_window() -> Result<()> {
    let (db, _) = fixture()?;
    db.execute_batch(
        r#"CREATE TABLE observation_feed(source, checked_at, received_at,payload);
    INSERT INTO observation_feed VALUES('solar',90000000,89999999,'[
    {"at":90000001,"satellite":18,"flux":20},
    {"at":90000000,"satellite":19,"flux":21},
    {"at":89999999,"satellite":0,"flux":18},
    {"at":89999999,"satellite":19,"flux":-4},
    {"at":3600000,"satellite":18,"flux":9},
    {"at":3600001,"satellite":18,"flux":3},
    {"at":89999998,"satellite":19,"flux":2},
    {"at":89999999,"satellite":19,"flux":1},
    {"at":89999999,"satellite":19,"flux":10}]');"#,
    )?;
    assert!(SolarFlux::read(&db, 89999998)?.is_none());
    let s = SolarFlux::read(&db, 90000000)?.unwrap();
    assert!(s.cached && !s.stale);
    assert_eq!(s.latest.flux_w_m2, 1.);
    assert_eq!(s.peak_24h.unwrap().satellite, 18);
    assert_eq!(s.samples.len(), 3);
    assert_eq!(s.sampled_minutes_24h, 2);
    assert_eq!(
        scene_preview(&db, 90000000)?
            .solar_xray
            .unwrap()
            .latest
            .flux_w_m2,
        1.
    );
    assert!(serde_json::to_value(&s).unwrap().get("samples").is_none());
    assert!(!SolarFlux::read(&db, 91799999)?.unwrap().stale);
    assert!(SolarFlux::read(&db, 91800000)?.unwrap().stale);
    let old = SolarFlux::read(&db, 176400000)?.unwrap();
    assert!(old.samples.is_empty() && old.peak_24h.is_none());
    db.execute_batch("UPDATE observation_feed SET payload='bad'")?;
    assert!(SolarFlux::read(&db, 90000000)?.is_none());
    Ok(())
}
#[test]
fn latest_tip_and_observed_weather() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE space_track_tip(norad_id,msg_epoch,decay_epoch,window_min);
    INSERT INTO space_track_tip VALUES
     (8,'2026-01-01T01:00:00Z','2026-01-03T00:00:00Z',1),
     (8,'2026-01-01T02:00:00Z','2026-01-09T00:00:00Z',2),
     (9,'2026-01-01T23:00:00Z','2026-01-02T01:00:00Z',NULL);
    CREATE TABLE space_weather(day,kp_json,ap_avg);
    CREATE TABLE environment_driver(day,flux_quality);
    INSERT INTO space_weather VALUES ('2026-01-01','[10,20,30,40,50,60,70,80]',20),('2025-12-31','[0,10,0,20,0,17,0,0]',3);
    INSERT INTO environment_driver VALUES ('2026-01-01','PRD'),('2025-12-31','OBS');")?;
    let r = read(&db, at)?;
    let tips = r.tip.unwrap();
    assert_eq!(tips.len(), 1);
    assert_eq!(tips[0].norad, 9);
    let preview = scene_preview(&db, at)?;
    let tip = preview.tip.unwrap();
    assert_eq!(tip.next_prediction, Some(tips[0].predicted));
    assert_eq!((tip.within_24h, tip.events, tip.conflicting), (1, 1, 0));
    assert_eq!(preview.tip_clock.unwrap().state, SyncState::Unconfirmed);
    assert_eq!(preview.last_observed.unwrap().day, "2025-12-31");
    let boundary = tips[0].predicted - Duration::hours(24);
    assert!(tips[0].within_day(boundary));
    assert!(!tips[0].within_day(boundary - Duration::milliseconds(1)));
    db.execute_batch(
        "INSERT INTO space_track_tip VALUES
    (9,'2026-01-02T00:00:00Z','2026-01-02T00:00:00Z',2),
    (7,'2026-01-01T01:00:00Z','2026-01-05T00:00:00Z',30),
    (7,'2026-01-01T02:00:00+01:00','2026-01-06T00:00:00Z',30),
    (7,'2026-01-02T00:00:01Z','2026-01-07T00:00:00Z',30);",
    )?;
    let latest = read(&db, at)?.tip.unwrap();
    assert_eq!(latest.len(), 1);
    assert!(latest[0].conflicting && latest[0].previous.is_none());
    assert_eq!(latest[0].norad, 7);
    let tip = scene_preview(&db, at)?.tip.unwrap();
    assert_eq!((tip.within_24h, tip.events, tip.conflicting), (0, 1, 1));
    assert!(tip.next_prediction.is_none());
    let w = r.last_observed.unwrap();
    assert_eq!(w.max_kp, 2.);
    assert_eq!(w.age_days, 2);
    assert!(!w.stale);
    assert!(
        weather(&db, assessment_time(at + 86400000)?)?
            .unwrap()
            .stale
    );
    assert!(r.solar_xray.is_none());
    Ok(())
}
#[test]
fn comparable_operator_epochs_and_identity() -> Result<()> {
    let (db, at) = fixture()?;
    db.execute_batch("CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
        INSERT INTO ct_gp VALUES(1,'2020-001A','2026-01-02T00:00:00Z',15.1,0.0001,50.,0.,0.,0.,0,0.);
        CREATE TABLE ct_supgp AS SELECT 'supgp-css' feed,* FROM ct_gp;
        INSERT INTO ct_supgp SELECT 'supgp-iss',* FROM ct_gp;
        INSERT INTO ct_supgp VALUES
        ('supgp-css',1,'2020-001A','2026-01-02T06:00:00Z',15.1,0.0001,50.,0.,0.,11.,0,0.),
        ('supgp-css',1,'2020-001A','2026-01-01T18:00:00Z',15.1,0.0001,50.,0.,0.,2.,0,0.),
        ('supgp-css',2,'2020-002A','2025-12-31T23:59:59Z',15.1,0.0001,50.,0.,0.,0.,0,0.),
        ('supgp-css',5,'2020-005Z','2026-01-01T18:00:00Z',15.1,0.0001,50.,0.,0.,0.,0,0.);
        CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
        INSERT INTO socrates_event VALUES(1,2,'2026-01-02T01:00:00Z',0.8,7);")?;
    let a = read(&db, at)?;
    let c = a.operator_coverage.unwrap();
    assert_eq!(a.recent_by_source["supgp"], 1);
    assert_eq!(a.recent_supgp_only, Some(0));
    assert_eq!(a.bands[4].recent_including_supgp, Some(1));
    assert_eq!(a.bands[4].recent_supgp_only, Some(0));
    assert_eq!(a.recent_including_supgp, Some(1));
    assert_eq!((c.matched_leo, c.compared_leo), (2, 1));
    let css = &c.feeds["supgp-css"];
    assert_eq!((css.recent_supgp, css.compared_leo), (1, 1));
    assert_eq!((css.median_km, css.p95_km), (Some(0.), Some(0.)));
    let v = a.socrates_within_1km.unwrap().earliest.unwrap();
    assert_eq!(v.fit_differences.len(), 2);
    assert_eq!(v.fit_differences[0].at, a.as_of);
    assert_eq!(v.miss_km, Some(0.8));
    db.execute_batch("UPDATE ct_gp SET anomaly=1")?;
    assert!(
        read(&db, at)?.operator_coverage.unwrap().feeds["supgp-css"]
            .median_km
            .unwrap()
            > 100.
    );
    db.execute_batch("UPDATE ct_gp SET intl='2000-001A'")?;
    db.execute_batch("UPDATE ct_gp SET epoch='2025-12-29T00:00:00Z'")?;
    let stale = read(&db, at)?;
    assert_eq!(stale.population.recent_elements, Some(0));
    assert_eq!(stale.recent_supgp_only, Some(1));
    assert_eq!(stale.bands[4].recent_supgp_only, Some(1));
    assert_eq!(
        stale
            .bands
            .iter()
            .filter_map(|b| b.recent_including_supgp)
            .sum::<usize>(),
        1
    );
    assert_eq!(stale.recent_including_supgp, Some(1));
    db.execute_batch("UPDATE ct_supgp SET anomaly=5 WHERE feed='supgp-iss'")?;
    assert_eq!(read(&db, at)?.recent_supgp_only, Some(0));
    assert_eq!(read(&db, at)?.operator_coverage.unwrap().compared_leo, 0);
    Ok(())
}
