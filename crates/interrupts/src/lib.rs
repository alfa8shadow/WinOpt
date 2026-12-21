use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptSourceInventory {
    pub device_id: Option<String>,
    pub description: Option<String>,
    pub interrupt_count: Option<u64>,
    pub dpc_count: Option<u64>,
    pub status: ProbeStatus,
    pub observed_at_unix_ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterruptInventory {
    pub sources: Vec<InterruptSourceInventory>,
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

pub trait InterruptProbe {
    fn enumerate(&self) -> Result<InterruptInventory, InterruptProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum InterruptProbeError {
    #[error("interrupt inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("interrupt inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_counters_remain_optional_when_not_exposed() {
        let source = InterruptSourceInventory {
            device_id: None,
            description: None,
            interrupt_count: None,
            dpc_count: None,
            status: ProbeStatus::Unsupported,
            observed_at_unix_ms: None,
            reason: Some("counter is not exposed".to_owned()),
        };
        assert!(source.interrupt_count.is_none());
        assert_eq!(source.status, ProbeStatus::Unsupported);
    }
}
