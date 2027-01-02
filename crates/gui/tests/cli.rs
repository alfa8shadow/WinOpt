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
fn process_picker_supplies_the_full_identity_required_for_trials() {
    let output = Command::new(env!("CARGO_BIN_EXE_WinOpt"))
        .arg("--diag")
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

#[test]
fn benchmark_selects_one_recorded_pid_and_swap_chain_before_statistics() {
    let csv = test_path("multi.csv");
    let json = test_path("multi.json");
    let _cleanup = TestFiles(vec![csv.clone(), json.clone()]);
    fs::write(&csv, "ProcessID,SwapChainAddress,TimeInMs,MsBetweenPresents,MsGPUBusy\n4,0xa,100,10,5\n8,0xb,100,1,1\n4,0xc,100,25,19\n4,0xA,110,10,3\n").unwrap();
    fs::write(
        &json,
        r#"[
      {"PID":4,"SwapChain":"0xa","TimeInMs":100,"MsBetweenPresents":10,"MsGPUBusy":5},
      {"PID":8,"SwapChain":"0xb","TimeInMs":100,"MsBetweenPresents":1,"MsGPUBusy":1},
      {"PID":4,"SwapChain":"0xc","TimeInMs":100,"MsBetweenPresents":25,"MsGPUBusy":19},
      {"PID":"4","SwapChain":"0xA","TimeInMs":110,"MsBetweenPresents":10,"MsGPUBusy":3}
    ]"#,
    )
    .unwrap();
    for file in [csv, json] {
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_WinOpt"))
                .arg("--diag")
                .arg("--benchmark")
                .arg(&file)
                .args(args)
                .output()
                .unwrap()
        };
        for args in [
            &[][..],
            &["--process-id", "4"],
            &["--process-id", "0"],
            &["--process-id", "25"],
            &["--process-id", "4", "--swap-chain", "0xb"],
            &["--process-id", "8", "--process-id", "4"],
        ] {
            let result = run(args);
            assert!(!result.status.success());
            assert!(result.stdout.is_empty());
        }
        let result = run(&["--process-id", "4", "--swap-chain", "0xa"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["summary"]["frame_count"], 2);
        assert_eq!(report["summary"]["average_fps"], 100.);
        assert_eq!(report["timings"]["gpu_busy"]["p95_ms"], 5.);
        assert_eq!(report["process_id"], 4);
    }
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

#[test]
fn device_check_returns_only_summary_fields_and_rejects_writes() {
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_WinOpt"))
            .args(["--diag", "--device-check"])
            .args(extra)
            .output()
            .unwrap()
    };
    let output = run(&[]);
    assert!(output.status.success());
    let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(data["schema"], "winopt-device-v1");
    assert!(data["ram_bytes"].as_u64().unwrap() > 0);
    assert!(data["logical_processors"].as_u64().unwrap() > 0);
    let topology = &data["cpu_topology"];
    assert_eq!(topology["logical_processors"], data["logical_processors"]);
    assert!(topology["architecture"].is_string());
    assert_eq!(topology.as_object().unwrap().len(), 5);
    let allowed = [
        "schema",
        "cpu_interval_s",
        "cpu_percent",
        "logical_processors",
        "cpu_topology",
        "ram_bytes",
        "available_bytes",
        "external_supply",
        "battery",
        "charge_percent",
        "energy_saver",
        "balanced_active",
        "balanced_ac_epp",
        "balanced_ac_epp1",
        "class1_required",
        "cpu_sets",
        "balanced_ac_boost",
        "power_check",
    ];
    assert_eq!(data.as_object().unwrap().len(), allowed.len());
    for key in allowed {
        assert!(data.get(key).is_some());
    }
    #[cfg(not(windows))]
    assert_eq!(data["power_check"], "unknown");
    assert!(!run(&["--approved"]).status.success());
}
