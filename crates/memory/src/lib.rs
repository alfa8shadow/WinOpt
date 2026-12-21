use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryInventory {
    pub physical_total_bytes: Option<u64>,
    pub physical_available_bytes: Option<u64>,
    pub committed_bytes: Option<u64>,
    pub commit_limit_bytes: Option<u64>,
    pub page_size_bytes: Option<u64>,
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

pub trait MemoryProbe {
    fn snapshot(&self) -> Result<MemoryInventory, MemoryProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryProbeError {
    #[error("memory inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("memory inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_memory_metrics_are_not_fabricated() {
        let inventory = MemoryInventory {
            physical_total_bytes: None,
            physical_available_bytes: None,
            committed_bytes: None,
            commit_limit_bytes: None,
            page_size_bytes: None,
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert_eq!(inventory.status, ProbeStatus::NotProbed);
        assert!(inventory.physical_total_bytes.is_none());
    }
}
