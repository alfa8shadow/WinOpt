use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInventory {
    pub name: String,
    pub display_name: Option<String>,
    pub state: ServiceState,
    pub start_type: Option<ServiceStartType>,
    pub process_id: Option<u32>,
    pub observed_at_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceState {
    Running,
    Stopped,
    StartPending,
    StopPending,
    Paused,
    PausePending,
    ContinuePending,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceStartType {
    Boot,
    System,
    Automatic,
    Manual,
    Disabled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInventoryResult {
    pub services: Vec<ServiceInventory>,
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

pub trait ServiceProbe {
    fn enumerate(&self) -> Result<ServiceInventoryResult, ServiceProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceProbeError {
    #[error("service inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("service inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_represents_states_without_recommending_changes() {
        let service = ServiceInventory {
            name: "Example".to_owned(),
            display_name: None,
            state: ServiceState::Stopped,
            start_type: Some(ServiceStartType::Manual),
            process_id: None,
            observed_at_unix_ms: None,
        };
        assert_eq!(service.state, ServiceState::Stopped);
        assert_eq!(service.start_type, Some(ServiceStartType::Manual));
    }
}
