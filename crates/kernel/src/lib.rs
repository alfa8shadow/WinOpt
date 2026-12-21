use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelDriverObservation {
    pub name: String,
    pub image_path: Option<String>,
    pub service_name: Option<String>,
    pub signed: Option<bool>,
    pub observed_at_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelInventory {
    pub drivers: Vec<KernelDriverObservation>,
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

pub trait KernelInventoryProbe {
    fn snapshot(&self) -> Result<KernelInventory, KernelProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum KernelProbeError {
    #[error("kernel inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("kernel inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_inventory_is_observation_only_and_unprobed_by_default() {
        let inventory = KernelInventory {
            drivers: Vec::new(),
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert_eq!(inventory.status, ProbeStatus::NotProbed);
        assert!(inventory.drivers.is_empty());
    }
}
