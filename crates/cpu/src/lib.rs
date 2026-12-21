use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuCoreInventory {
    pub logical_processor_index: u32,
    pub core_index: Option<u32>,
    pub numa_node: Option<u32>,
    pub efficiency_class: Option<u8>,
    pub current_frequency_hz: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuInventory {
    pub name: Option<String>,
    pub vendor: Option<String>,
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
}
