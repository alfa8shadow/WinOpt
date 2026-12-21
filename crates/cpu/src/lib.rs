use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::System;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCoreInventory {
    pub logical_processor_index: u32,
    /// Unknown unless a platform-specific topology API supplied an exact mapping.
    pub core_index: Option<u32>,
    pub numa_node: Option<u32>,
    /// Windows hybrid efficiency class; left unset by the portable sysinfo provider.
    pub efficiency_class: Option<u8>,
    pub current_frequency_hz: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuInventory {
    pub name: Option<String>,
    pub vendor: Option<String>,
    /// sysinfo does not expose the per-CPU microcode revision.
    pub microcode_revision: Option<String>,
    pub logical_processors: Vec<CpuCoreInventory>,
    pub status: ProbeStatus,
    pub observed_at_unix_ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProbeStatus {
    Available,
    Unavailable,
    Unsupported,
    NotProbed,
}

pub trait CpuProbe {
    fn snapshot(&self) -> Result<CpuInventory, CpuProbeError>;
}

/// Portable, read-only CPU inventory backed by sysinfo.
/// It deliberately does not infer physical-core mapping, NUMA placement,
/// Intel hybrid efficiency classes, or microcode revisions.
#[derive(Debug, Default, Clone, Copy)]
pub struct SysinfoCpuProbe;

impl CpuProbe for SysinfoCpuProbe {
    fn snapshot(&self) -> Result<CpuInventory, CpuProbeError> {
        let mut system = System::new()
            .map_err(|error| CpuProbeError::Unavailable(error.to_string()))?;
        system.refresh_cpu_all();
        system.refresh_cpu_frequency();

        let cpus = system.cpus();
        if cpus.is_empty() {
            return Err(CpuProbeError::Unavailable(
                "sysinfo did not report any logical processors".to_owned(),
            ));
        }

        let first = &cpus[0];
        let name = nonempty(first.brand());
        let vendor = nonempty(first.vendor_id());
        let mut logical_processors = Vec::with_capacity(cpus.len());

        for (index, cpu) in cpus.iter().enumerate() {
            let logical_processor_index = u32::try_from(index).map_err(|_| {
                CpuProbeError::Unavailable(
                    "logical processor index exceeds the supported range".to_owned(),
                )
            })?;
            logical_processors.push(CpuCoreInventory {
                logical_processor_index,
                core_index: None,
                numa_node: None,
                efficiency_class: None,
                current_frequency_hz: frequency_mhz_to_hz(cpu.frequency()),
            });
        }

        let observed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64);

        Ok(CpuInventory {
            name,
            vendor,
            microcode_revision: None,
            logical_processors,
            status: ProbeStatus::Available,
            observed_at_unix_ms,
            reason: Some(
                "Portable provider: core mapping, NUMA placement, hybrid efficiency class and microcode are not exposed by sysinfo and remain unknown."
                    .to_owned(),
            ),
        })
    }
}

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// sysinfo reports CPU frequency in MHz. Keep zero or overflowing values unknown.
fn frequency_mhz_to_hz(frequency_mhz: u64) -> Option<u64> {
    if frequency_mhz == 0 {
        None
    } else {
        frequency_mhz.checked_mul(1_000_000)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CpuProbeError {
    #[error("CPU inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("CPU inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_inventory_does_not_assume_processor_topology() {
        let inventory = CpuInventory {
            name: None,
            vendor: None,
            microcode_revision: None,
            logical_processors: Vec::new(),
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert!(inventory.logical_processors.is_empty());
        assert_eq!(inventory.status, ProbeStatus::NotProbed);
    }

    #[test]
    fn frequency_is_converted_from_megahertz_without_inventing_zero_values() {
        assert_eq!(frequency_mhz_to_hz(4_800), Some(4_800_000_000));
        assert_eq!(frequency_mhz_to_hz(0), None);
        assert_eq!(frequency_mhz_to_hz(u64::MAX), None);
    }

    #[test]
    fn sysinfo_probe_reports_each_logical_processor_and_leaves_topology_unknown() {
        let inventory = SysinfoCpuProbe
            .snapshot()
            .expect("the CI host should report CPU inventory");

        assert_eq!(inventory.status, ProbeStatus::Available);
        assert!(!inventory.logical_processors.is_empty());
        assert!(inventory
            .logical_processors
            .iter()
            .enumerate()
            .all(|(index, processor)| {
                u32::try_from(index).ok() == Some(processor.logical_processor_index)
            }));
        assert!(
            inventory
                .logical_processors
                .iter()
                .all(|processor| processor.core_index.is_none()
                    && processor.numa_node.is_none()
                    && processor.efficiency_class.is_none())
        );
        assert!(inventory.microcode_revision.is_none());
        assert!(inventory.observed_at_unix_ms.is_some());
        assert!(inventory.reason.is_some());
    }

    #[test]
    fn inventory_round_trips_through_json() {
        let inventory = SysinfoCpuProbe
            .snapshot()
            .expect("the CI host should report CPU inventory");
        let json = serde_json::to_string(&inventory).expect("inventory serializes");
        let decoded: CpuInventory = serde_json::from_str(&json).expect("inventory deserializes");
        assert_eq!(decoded, inventory);
    }
}
