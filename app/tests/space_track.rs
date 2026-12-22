use serde_json::Value;
use std::{fs, process::Command};
#[test]
fn credentials_gate_read_only_schedule() {
    let dir = std::env::temp_dir().join(format!(
        "ss-st-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("base.sqlite");
    drop(rusqlite::Connection::open(&file).unwrap());
    for enabled in [false, true] {
        let result = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(&dir)
            .env("SPACE_SAFETY_BASE_DB", &file)
            .env("SPACE_SAFETY_ST_BUDGET_DIR", dir.join("budget"))
            .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
            .env_remove("SPACE_SAFETY_DISCOS_TOKEN")
            .env("SPACE_SAFETY_SPACETRACK_USER", "test@example.org")
            .env(
                "SPACE_SAFETY_SPACETRACK_PASS",
                if enabled { "mock-secret" } else { "" },
            )
            .args(["data-schedule", "--once", "--dry-run"])
            .output()
            .unwrap();
        assert!(result.status.success());
        for data in [&result.stdout, &result.stderr] {
            let text = String::from_utf8_lossy(data);
            assert!(!text.contains("mock-secret") && !text.contains("test@example.org"));
        }
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let row = report["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "space-track-cdm-public");
        assert_eq!(row.is_some(), enabled);
        for (id, minutes) in [
            ("space-track-gp", 120),
            ("space-track-satcat", 1440),
            ("space-track-tip", 360),
            ("space-track-decay", 1440),
            ("space-track-boxscore", 1440),
            ("space-track-launch-site", 1440),
        ] {
            let feed = report["sources"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id);
            assert_eq!(feed.is_some(), enabled);
            if let Some(f) = feed {
                assert_eq!(f["interval_minutes"], minutes)
            }
        }
        if let Some(r) = row {
            assert_eq!(r["interval_minutes"], 60);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(file.metadata().unwrap().len(), 0);
    }
    fs::remove_dir_all(dir).unwrap();
}
