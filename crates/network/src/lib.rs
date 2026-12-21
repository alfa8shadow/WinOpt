use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionObservation {
    pub process_id: Option<u32>,
    pub local_endpoint: Option<String>,
    pub remote_endpoint: Option<String>,
    pub state: ConnectionState,
    pub observed_at_unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    Established,
    Listening,
    Closing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkObservation {
    pub connections: Vec<ConnectionObservation>,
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

/// Observation-only contract; intentionally no traffic control or configuration API.
pub trait NetworkProbe {
    fn snapshot(&self) -> Result<NetworkObservation, NetworkProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkProbeError {
    #[error("network observation is unavailable: {0}")]
    Unavailable(String),
    #[error("network observation is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unprobed_network_state_contains_no_assumed_measurements() {
        let observation = NetworkObservation {
            connections: Vec::new(),
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert_eq!(observation.status, ProbeStatus::NotProbed);
        assert!(observation.connections.is_empty());
    }
}
