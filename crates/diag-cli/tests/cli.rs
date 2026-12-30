use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use winopt_rollback::TransactionIntent;
use winopt_storage::Storage;

struct TestFiles(Vec<PathBuf>);

impl Drop for TestFiles {
    fn drop(&mut self) {
        for path in &self.0 {
            for suffix in ["", "-wal", "-shm"] {
                let mut file_name = path.as_os_str().to_owned();
                file_name.push(suffix);
                let _ = fs::remove_file(PathBuf::from(file_name));
            }
        }
    }
}

fn test_path(extension: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        ".winopt-cli-e2e-{}.{}",
        std::process::id(),
        extension
    ))
}

#[test]
fn cli_reports_live_diagnostics_measured_benchmarks_and_pending_records() {
    let csv_path = test_path("csv");
    let database_path = test_path("db");
    let _cleanup = TestFiles(vec![csv_path.clone(), database_path.clone()]);

    fs::write(
        &csv_path,
        "TimeInSeconds,MsBetweenPresents,Dropped\n0.0,16.0,0\n0.016,17.0,0\n",
    )
    .expect("test PresentMon data should be written");

    let diagnostics = Command::new(env!("CARGO_BIN_EXE_winopt-diag"))
        .arg("--json")
        .output()
        .expect("diagnostics command should execute");
    assert!(diagnostics.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&diagnostics.stdout).expect("diagnostics output should be JSON");
    assert_eq!(report["read_only"], true);
    assert_eq!(report["windows_settings_modified"], false);
    assert!(report["telemetry"]["cpu"]["usage_percent"].is_number());
    assert!(report["hardware"]["cpu"]["logical_processors"].is_number());
    assert!(report["cpu_inventory"]["logical_processors"].is_array());
    assert!(report["memory_inventory"]["physical_total_bytes"].is_number());
    assert!(report["network_inventory"]["interfaces"].is_array());
    assert!(report["gpu"].is_object());

    let benchmark = Command::new(env!("CARGO_BIN_EXE_winopt-diag"))
        .args(["--benchmark", csv_path.to_str().expect("path is UTF-8")])
        .output()
        .expect("benchmark command should execute");
    assert!(benchmark.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&benchmark.stdout).expect("benchmark output should be JSON");
    assert_eq!(report["measurement_source"], "PresentMon input");
    assert_eq!(report["summary"]["frame_count"], 2);

    let mut storage = Storage::open(&database_path).expect("test database should initialize");
    storage
        .create_intent(&TransactionIntent {
            transaction_id: "pending-test".to_owned(),
            description: "End-to-end read-only inspection".to_owned(),
            created_at_unix_ms: 100,
        })
        .expect("pending test record should persist");
    drop(storage);

    let restore = Command::new(env!("CARGO_BIN_EXE_winopt-diag"))
        .args([
            "--restore-db",
            database_path.to_str().expect("path is UTF-8"),
        ])
        .output()
        .expect("restore inspection command should execute");
    assert!(restore.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&restore.stdout).expect("restore output should be JSON");
    assert_eq!(report["read_only"], true);
    assert_eq!(
        report["pending_transactions"][0]["intent"]["transaction_id"],
        "pending-test"
    );
    assert_eq!(report["pending_transactions"][0]["state"], "Intent");
}

#[test]
fn process_picker_supplies_the_full_identity_required_for_trials() {
    let output = Command::new(env!("CARGO_BIN_EXE_winopt-diag"))
        .arg("--processes")
        .output()
        .unwrap();
    assert!(output.status.success());
    let processes: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let this = processes
        .iter()
        .find(|p| p["pid"] == std::process::id())
        .unwrap();
    assert!(this["started_unix_s"].as_u64().is_some_and(|s| s > 0));
    assert!(this["name"].as_str().is_some_and(|s| !s.is_empty()));
}
