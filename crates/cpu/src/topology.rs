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

/// A physical core including all its visible SMT siblings. CPU Set IDs
/// are opaque identifiers, not indices into an affinity mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Core {
    pub group: u16,
    pub index: u8,
    pub class: u8,
    pub ids: Vec<u32>,
    pub reserved: bool,
}

impl Core {
    pub fn key(&self) -> u32 {
        (u32::from(self.group) << 8) | u32::from(self.index)
    }
}

pub fn topology_summary() -> Result<TopologySummary, CpuProbeError> {
    inventory().map(|(summary, _)| summary)
}

pub fn physical_cores() -> Result<Vec<Core>, CpuProbeError> {
    inventory().map(|(_, cores)| cores)
}

/// Blocking. Run on a worker on demand, never on a telemetry timer.
#[cfg(windows)]
fn inventory() -> Result<(TopologySummary, Vec<Core>), CpuProbeError> {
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
    parse(&output.stdout)
}

#[cfg(not(windows))]
fn inventory() -> Result<(TopologySummary, Vec<Core>), CpuProbeError> {
    Err(CpuProbeError::Unsupported(
        "Windows CPU Sets required".into(),
    ))
}

#[cfg(any(windows, test))]
fn parse(mut data: &[u8]) -> Result<(TopologySummary, Vec<Core>), CpuProbeError> {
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
        let entry = cores.entry((group, core)).or_insert_with(|| Core {
            group,
            index: core,
            class,
            ids: Vec::new(),
            reserved: false,
        });
        if entry.class != class {
            return Err(invalid());
        }
        entry
            .ids
            .push(u32::from_le_bytes([row[8], row[9], row[10], row[11]]));
        // Allocated or RealTime sets may be reserved for another application.
        entry.reserved |= row[19] & 0x0a != 0;
    }
    if cores.is_empty() {
        return Err(invalid());
    }
    let mut classes = BTreeMap::new();
    for core in cores.values_mut() {
        core.ids.sort_unstable();
        *classes.entry(core.class).or_default() += 1;
    }
    Ok((
        TopologySummary {
            physical_cores: cores.len(),
            logical_processors: threads.len(),
            smt_cores: cores.values().filter(|core| core.ids.len() > 1).count(),
            groups: groups.len(),
            efficiency_classes: classes.into_iter().collect(),
        },
        cores.into_values().collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summarize(data: &[u8]) -> Result<TopologySummary, CpuProbeError> {
        parse(data).map(|p| p.0)
    }

    #[test]
    fn keeps_opaque_ids_siblings_and_reservations() {
        let mut a = record(0, 0, 2, 1);
        a[8..12].copy_from_slice(&770_u32.to_le_bytes());
        let mut b = record(0, 1, 2, 1);
        b[19] = 2;
        let (_, cores) = parse(&[a, b, record(1, 0, 2, 0)].concat()).unwrap();
        assert_eq!(cores[0].ids, [1, 770]);
        assert!(cores[0].reserved);
        assert_ne!(cores[0].key(), cores[1].key());
    }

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
