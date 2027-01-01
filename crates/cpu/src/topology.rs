//! One-shot Windows CPU Set inventory. No affinity or scheduling changes.
//! See https://learn.microsoft.com/windows/win32/api/winnt/ns-winnt-system_cpu_set_information
use super::CpuProbeError;
#[cfg(any(windows, test))]
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologySummary {
    pub physical_cores: usize,
    pub logical_processors: usize,
    /// Cores with multiple visible threads, not inferred SMT capability.
    pub smt_cores: usize,
    pub groups: usize,
    /// (Windows efficiency class, physical cores), ascending by class.
    /// Higher classes favor performance. One class does not prove a specific core type.
    pub efficiency_classes: Vec<(u8, usize)>,
}

/// Blocking. Run on a worker on demand, never on a telemetry timer.
#[cfg(windows)]
pub fn topology_summary() -> Result<TopologySummary, CpuProbeError> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
    let shell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| CpuProbeError::Unavailable("Missing absolute SystemRoot".into()))?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = Command::new(shell)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .args([
            "-NoProfile",
            "-NoLogo",
            "-NonInteractive",
            "-Command",
            include_str!("topology.ps1"),
        ])
        .output()
        .map_err(|error| CpuProbeError::Unavailable(error.to_string()))?;
    if !output.status.success() {
        return Err(CpuProbeError::Unavailable(format!(
            "CPU Set query failed ({})",
            output.status
        )));
    }
    summarize(&output.stdout)
}

#[cfg(not(windows))]
pub fn topology_summary() -> Result<TopologySummary, CpuProbeError> {
    Err(CpuProbeError::Unsupported(
        "Windows CPU Sets required".into(),
    ))
}

#[cfg(any(windows, test))]
fn summarize(mut data: &[u8]) -> Result<TopologySummary, CpuProbeError> {
    let invalid = || CpuProbeError::Unavailable("Missing or inconsistent CPU Set data".into());
    let mut groups = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut threads = BTreeSet::new();
    let mut cores = BTreeMap::new();
    while !data.is_empty() {
        let header = data.first_chunk::<8>().ok_or_else(invalid)?;
        let size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if size < header.len() || size > data.len() {
            return Err(invalid());
        }
        let (record, rest) = data.split_at(size);
        data = rest;
        if header[4..] != [0; 4] {
            continue; // Future record type. Size includes its header.
        }
        // SYSTEM_CPU_SET_INFORMATION (winnt.h), use Size as stride even for extended records.
        let row = record.first_chunk::<32>().ok_or_else(invalid)?;
        let group = u16::from_le_bytes([row[12], row[13]]);
        let (logical, core, class) = (row[14], row[15], row[18]);
        if logical >= 64 || !ids.insert(&row[8..12]) || !threads.insert((group, logical)) {
            return Err(invalid());
        }
        groups.insert(group);
        let (previous_class, count) = cores.entry((group, core)).or_insert((class, 0_usize));
        if *previous_class != class {
            return Err(invalid());
        }
        *count += 1;
    }
    if cores.is_empty() {
        return Err(invalid());
    }
    let mut classes = BTreeMap::new();
    for &(class, _) in cores.values() {
        *classes.entry(class).or_default() += 1;
    }
    Ok(TopologySummary {
        physical_cores: cores.len(),
        logical_processors: threads.len(),
        smt_cores: cores.values().filter(|(_, count)| *count > 1).count(),
        groups: groups.len(),
        efficiency_classes: classes.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(group: u16, logical: u8, core: u8, class: u8) -> [u8; 32] {
        let mut bytes = [0; 32];
        bytes[0] = 32;
        bytes[8] = logical;
        bytes[9..11].copy_from_slice(&group.to_le_bytes());
        bytes[12..14].copy_from_slice(&group.to_le_bytes());
        bytes[14] = logical;
        bytes[15] = core;
        bytes[18] = class;
        bytes
    }

    #[test]
    fn counts_physical_cores_per_class_across_groups() -> Result<(), CpuProbeError> {
        let records = [
            record(0, 0, 0, 2),
            record(0, 1, 0, 2),
            record(0, 2, 2, 0),
            record(1, 0, 0, 0),
        ];
        assert_eq!(
            summarize(&records.concat())?,
            TopologySummary {
                physical_cores: 3,
                logical_processors: 4,
                smt_cores: 1,
                groups: 2,
                efficiency_classes: vec![(0, 2), (2, 1)]
            }
        );
        Ok(())
    }

    #[test]
    fn honors_record_sizes_and_skips_unknown_types() -> Result<(), CpuProbeError> {
        let mut bytes = vec![8, 0, 0, 0, 1, 0, 0, 0];
        let mut extended = record(0, 0, 0, 0);
        extended[0] = 40;
        bytes.extend(extended);
        bytes.extend([0; 8]);
        bytes.extend(record(0, 1, 0, 0));
        assert_eq!(summarize(&bytes)?.efficiency_classes, vec![(0, 1)]);
        Ok(())
    }

    #[test]
    fn rejects_corruption_duplicates_and_inconsistent_siblings() {
        let first = record(0, 0, 0, 0);
        for size in 0..32 {
            assert!(summarize(&first[..size]).is_err());
        }
        assert!(summarize(&[0; 32]).is_err());
        let mut duplicate_id = record(0, 1, 1, 0);
        duplicate_id[8] = 0;
        for other in [first, duplicate_id, record(0, 1, 0, 1), record(0, 64, 1, 0)] {
            assert!(summarize(&[first, other].concat()).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows PowerShell with Add-Type enabled"]
    fn read_live_cpu_sets() -> Result<(), CpuProbeError> {
        let summary = topology_summary()?;
        println!("{summary:?}");
        assert!(summary.physical_cores > 0);
        assert!(summary.logical_processors >= summary.physical_cores);
        Ok(())
    }
}
