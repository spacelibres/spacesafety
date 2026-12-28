use super::super::tests::fixture;
use super::*;
fn schedule(input: &str) -> Result<Schedule> {
    Schedule::parse(
        &input
            .split_whitespace()
            .map(String::from)
            .collect::<Vec<_>>(),
    )
}
fn run_case(db: &mut Connection, args: &str) -> Result<Value> {
    execute(db, &schedule(args)?, &AtomicBool::new(false))
}
#[test]
fn shard_boundaries_and_resume_after_failure() -> Result<()> {
    let (mut db, path) = fixture(5)?;
    let preview = run_case(&mut db, "--size 2 --chunk 3 --threads 3 --window 30000")?;
    assert_eq!(preview["pairs"], 10);
    assert_eq!(preview["events"], 10);
    assert!(!db.table_exists(None, "ss_catalog_shard")?);
    let key = preview["confirmation"].as_str().unwrap();
    let apply = format!("--size 2 --apply {key} --resume");
    assert!(run_case(&mut db, &format!("{apply} --to 1")).is_err());
    db.execute_batch("CREATE TRIGGER interrupt BEFORE INSERT ON cdms WHEN NEW.seq=9 BEGIN SELECT RAISE(ABORT,'stop'); END")?;
    assert!(run_case(&mut db, &apply).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM cdms", [], |r| r.get::<_, i64>(0))?,
        7
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM ss_catalog_shard", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    db.execute_batch("DROP TRIGGER interrupt")?;
    drop(db);
    let mut db = Connection::open(&path)?;
    let part = run_case(&mut db, "--size 2 --from 1 --to 2 --resume")?;
    assert_eq!(part["pairs"], 3);
    assert_eq!(part["resumed_pairs"], 0);
    let rest = run_case(&mut db, &format!("{apply} --chunk 1"))?;
    assert_eq!(rest["resumed_pairs"], 7);
    assert_eq!(rest["cdms_written"], 3);
    assert_eq!(rest["events"], 10);
    let done = run_case(&mut db, &apply)?;
    assert_eq!(done["resumed_shards"], 3);
    assert_eq!(done["cdms_written"], 0);
    assert_eq!(done["resumed_pairs"], 10);
    assert!(run_case(&mut db, &format!("--apply {key} --size 3 --resume")).is_err());
    db.execute_batch("UPDATE objects SET hard_body_radius=8 WHERE id='o1'")?;
    assert!(run_case(&mut db, &apply).is_err());
    db.execute_batch(
        "UPDATE objects SET hard_body_radius=1 WHERE id='o1';DELETE FROM cdms WHERE seq=1",
    )?;
    assert!(run_case(&mut db, &apply).is_err());
    db.execute_batch("UPDATE ss_catalog_shard SET summary='{}' WHERE shard=1")?;
    assert!(run_case(&mut db, "--size 2 --from 1 --resume").is_err());
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}
#[test]
fn verify_time_filter_and_ranges() -> Result<()> {
    let (mut db, path) = fixture(6)?;
    db.execute_batch("UPDATE trajectory_files SET file_text=replace(file_text,'6900.05','7900.05') WHERE trajectory_id='t5'")?;
    let mut opts = Options::parse(&[])?;
    let baseline = super::super::execute(&mut db, &opts, &AtomicBool::new(false))?;
    assert_eq!(baseline["pairs"], 15);
    assert_eq!(baseline["pairs_with_events"], 10);
    for dt in [1, 30000, 90001, 600000] {
        opts.window_ms = dt;
        opts.threads = 3;
        let r = super::super::execute(&mut db, &opts, &AtomicBool::new(false))?;
        assert_eq!(r["events"], baseline["events"]);
        assert_eq!(r["pruned"], 5);
    }
    for size in [1, 2, 3, 4, 5, 6, 10] {
        let report = run_case(
            &mut db,
            &format!("--size {size} --block 3 --chunk 4 --window 20000"),
        )?;
        assert_eq!(report["pairs"], 15);
        assert_eq!(report["events"], 10);
        assert_eq!(report["newly_pruned"], 5);
    }
    for args in [
        "--size 0",
        "--from 2 --to 2",
        "--to 0",
        "--size 1 --size 2",
        "--resume --resume",
        "--from 9",
    ] {
        assert!(run_case(&mut db, args).is_err());
    }
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}
