use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::Networks;

const NETWORK_SAMPLE_WINDOW: Duration = Duration::from_millis(250);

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
pub struct NetworkInterfaceObservation {
    pub name: String,
    pub total_received_bytes: u64,
    pub total_transmitted_bytes: u64,
    pub received_bytes_per_second: Option<u64>,
    pub transmitted_bytes_per_second: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkObservation {
    /// TCP/process endpoint observations are not populated by the portable
    /// interface-counter provider and remain empty until a dedicated provider exists.
    pub connections: Vec<ConnectionObservation>,
    pub interfaces: Vec<NetworkInterfaceObservation>,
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

/// Holds interface counters between samples so rates use the real elapsed
/// interval without rebuilding the OS interface list or blocking the caller.
pub struct NetworkSampler {
    networks: Networks,
    last_sample: Instant,
}

impl NetworkSampler {
    pub fn new() -> Result<Self, NetworkProbeError> {
        let networks = Networks::new_with_refreshed_list()
            .map_err(|error| NetworkProbeError::Unavailable(error.to_string()))?;
        Ok(Self {
            networks,
            last_sample: Instant::now(),
        })
    }

    pub fn sample(&mut self) -> NetworkObservation {
        self.networks.refresh(true);
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_sample);
        self.last_sample = now;

        let mut interfaces: Vec<_> = self
            .networks
            .iter()
            .map(|(name, data)| NetworkInterfaceObservation {
                name: name.to_string_lossy().into_owned(),
                total_received_bytes: data.total_received(),
                total_transmitted_bytes: data.total_transmitted(),
                received_bytes_per_second: bytes_per_second(data.received(), elapsed),
                transmitted_bytes_per_second: bytes_per_second(data.transmitted(), elapsed),
            })
            .collect();
        interfaces.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
        });

        let available = !interfaces.is_empty();
        NetworkObservation {
            connections: Vec::new(),
            interfaces,
            status: if available {
                ProbeStatus::Available
            } else {
                ProbeStatus::Unavailable
            },
            observed_at_unix_ms: unix_ms(),
            reason: Some(
                "Per-interface byte counters are sampled. TCP connection states and process endpoint mapping are not provided by this portable provider."
                    .to_owned(),
            ),
        }
    }
}

/// Portable per-interface byte-counter probe for one-shot CLI diagnostics.
#[derive(Debug, Default, Clone, Copy)]
pub struct SysinfoNetworkProbe;

impl NetworkProbe for SysinfoNetworkProbe {
    fn snapshot(&self) -> Result<NetworkObservation, NetworkProbeError> {
        let mut sampler = NetworkSampler::new()?;
        std::thread::sleep(NETWORK_SAMPLE_WINDOW);
        Ok(sampler.sample())
    }
}

fn bytes_per_second(bytes: u64, elapsed: Duration) -> Option<u64> {
    let elapsed_nanos = elapsed.as_nanos();
    if elapsed_nanos == 0 {
        return None;
    }
    let rate = u128::from(bytes).checked_mul(1_000_000_000)? / elapsed_nanos;
    u64::try_from(rate).ok()
}

fn unix_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unprobed_network_state_contains_no_assumed_measurements() {
        let observation = NetworkObservation {
            connections: Vec::new(),
            interfaces: Vec::new(),
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert_eq!(observation.status, ProbeStatus::NotProbed);
        assert!(observation.connections.is_empty());
        assert!(observation.interfaces.is_empty());
    }

    #[test]
    fn byte_rate_uses_elapsed_window_and_checks_overflow() {
        assert_eq!(
            bytes_per_second(250, Duration::from_millis(250)),
            Some(1_000)
        );
        assert_eq!(bytes_per_second(1, Duration::ZERO), None);
        assert_eq!(bytes_per_second(u64::MAX, Duration::from_nanos(1)), None);
    }

    #[test]
    fn persistent_sampler_can_be_reused_without_reinitializing_interfaces() {
        let mut sampler = NetworkSampler::new().expect("sampler initializes");
        std::thread::sleep(Duration::from_millis(25));
        let first = sampler.sample();
        std::thread::sleep(Duration::from_millis(25));
        let second = sampler.sample();

        assert!(first.observed_at_unix_ms.is_some());
        assert!(second.observed_at_unix_ms.is_some());
        assert!(matches!(
            first.status,
            ProbeStatus::Available | ProbeStatus::Unavailable
        ));
        assert!(matches!(
            second.status,
            ProbeStatus::Available | ProbeStatus::Unavailable
        ));
        assert!(first.connections.is_empty());
        assert!(second.connections.is_empty());
    }

    #[test]
    fn sysinfo_provider_returns_explicit_status_and_only_measured_interfaces() {
        let observation = SysinfoNetworkProbe
            .snapshot()
            .expect("network provider should return an observation");
        assert!(observation.observed_at_unix_ms.is_some());
        assert!(matches!(
            observation.status,
            ProbeStatus::Available | ProbeStatus::Unavailable
        ));
        assert!(
            observation
                .interfaces
                .iter()
                .all(|interface| !interface.name.trim().is_empty())
        );
        assert!(observation.connections.is_empty());
    }
}

pub mod link;
