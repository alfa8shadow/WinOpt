use serde::{Deserialize, Serialize};
use std::io;

#[derive(Debug, Serialize, Deserialize)]
pub struct Allocation {
    pub pid: u32,
    pub name: Option<String>,
    pub adapter: String,
    pub dedicated_bytes: Option<u64>,
    pub shared_bytes: Option<u64>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub queue: Option<u64>,
    pub read_bps: Option<u64>,
    pub write_bps: Option<u64>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Adapter {
    pub name: Option<String>,
    pub driver: Option<String>,
    pub refresh_hz: Option<u32>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Counters {
    pub captured_utc: String,
    pub dpc_percent: Option<u64>,
    pub interrupt_percent: Option<u64>,
    pub page_reads_per_second: Option<u64>,
    pub pages_input_per_second: Option<u64>,
    pub commit_bytes: Option<u64>,
    pub commit_limit_bytes: Option<u64>,
    pub gpu_processes: Vec<Allocation>,
    pub disks: Vec<Disk>,
    pub adapters: Vec<Adapter>,
    pub missing: Vec<String>,
}
pub fn snapshot() -> io::Result<Counters> {
    let root =
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Windows required"))?;
    let mut cmd = std::process::Command::new(
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("counters.ps1"),
        ])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("Windows performance counters unavailable"));
    }
    serde_json::from_slice(&out.stdout).map_err(io::Error::other)
}

#[test]
fn unavailable_is_not_zero() {
    let report:Counters=serde_json::from_str(r#"{"captured_utc":"test","dpc_percent":0,"gpu_processes":[],"disks":[],"adapters":[],"missing":["memory"]}"#).unwrap();
    assert_eq!(report.dpc_percent, Some(0));
    assert_eq!(report.page_reads_per_second, None);
}
