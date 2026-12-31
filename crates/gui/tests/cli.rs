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

    let diagnostics = Command::new(env!("CARGO_BIN_EXE_WinOpt"))
        .arg("--diag")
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

    let benchmark = Command::new(env!("CARGO_BIN_EXE_WinOpt"))
        .arg("--diag")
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

    let restore = Command::new(env!("CARGO_BIN_EXE_WinOpt"))
        .arg("--diag")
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
fn single_file_worker_survives_relocation_and_reports_errors() {
    let dir = std::env::temp_dir().join(format!("WinOpt standalone {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("Standalone.exe");
    fs::copy(env!("CARGO_BIN_EXE_WinOpt"), &exe).unwrap();
    let run = |flag: &str| {
        Command::new(&exe)
            .current_dir(&dir)
            .args(["--diag", flag])
            .output()
            .unwrap()
    };
    let profiles = run("--profiles");
    let invalid = run("--unsupported-command");
    fs::remove_file(exe).unwrap();
    fs::remove_dir(dir).unwrap();
    assert!(profiles.status.success());
    assert!(
        serde_json::from_slice::<serde_json::Value>(&profiles.stdout)
            .unwrap()
            .is_array()
    );
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("unknown argument"));
}
