//! Versioned, typed message contract for the future GUI-to-service IPC channel.
//!
//! This module deliberately describes observation-only commands. Privileged
//! mutations must not be added here until the service has an authenticated
//! client boundary, an explicit approval flow, and durable rollback handling.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRequest {
    pub protocol_version: u16,
    pub request_id: u64,
    pub command: ServiceCommand,
}

impl ServiceRequest {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.protocol_version));
        }
        if self.request_id == 0 {
            return Err(ProtocolError::InvalidRequestId);
        }
        match &self.command {
            ServiceCommand::ObserveProcess { process_id } if *process_id == 0 => {
                Err(ProtocolError::InvalidProcessId)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum ServiceCommand {
    GetStatus,
    GetCapabilities,
    ObserveProcesses,
    ObserveProcess { process_id: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceResponse {
    pub protocol_version: u16,
    pub request_id: u64,
    pub result: ServiceResult,
}

impl ServiceResponse {
    /// Rejects stale, mismatched, or unsupported responses before a client
    /// can associate them with a pending request.
    pub fn validate_for(&self, request: &ServiceRequest) -> Result<(), ProtocolError> {
        request.validate()?;
        if self.protocol_version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.protocol_version));
        }
        if self.request_id != request.request_id {
            return Err(ProtocolError::MismatchedRequestId {
                expected: request.request_id,
                actual: self.request_id,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ServiceResult {
    Ok,
    Status {
        state: String,
    },
    Capabilities {
        names: Vec<String>,
    },
    Processes {
        process_ids: Vec<u32>,
    },
    ProcessObserved {
        process_id: u32,
        running: bool,
    },
    Error {
        code: ServiceErrorCode,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceErrorCode {
    InvalidRequest,
    UnsupportedCommand,
    PermissionDenied,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("unsupported IPC protocol version: {0}")]
    UnsupportedVersion(u16),
    #[error("request ID must be non-zero")]
    InvalidRequestId,
    #[error("process ID must be non-zero")]
    InvalidProcessId,
    #[error("IPC response request ID mismatch: expected {expected}, received {actual}")]
    MismatchedRequestId { expected: u64, actual: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(command: ServiceCommand) -> ServiceRequest {
        ServiceRequest {
            protocol_version: PROTOCOL_VERSION,
            request_id: 7,
            command,
        }
    }

    #[test]
    fn accepts_supported_observation_requests() {
        assert!(request(ServiceCommand::GetStatus).validate().is_ok());
        assert!(
            request(ServiceCommand::ObserveProcess { process_id: 42 })
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn rejects_unknown_versions_and_zero_request_ids() {
        let mut value = request(ServiceCommand::GetCapabilities);
        value.protocol_version += 1;
        assert_eq!(
            value.validate(),
            Err(ProtocolError::UnsupportedVersion(PROTOCOL_VERSION + 1))
        );

        let mut value = request(ServiceCommand::GetStatus);
        value.request_id = 0;
        assert_eq!(value.validate(), Err(ProtocolError::InvalidRequestId));
    }

    #[test]
    fn rejects_zero_process_id() {
        assert_eq!(
            request(ServiceCommand::ObserveProcess { process_id: 0 }).validate(),
            Err(ProtocolError::InvalidProcessId)
        );
    }

    #[test]
    fn request_round_trips_through_json() {
        let original = request(ServiceCommand::ObserveProcess { process_id: 42 });
        let encoded = serde_json::to_string(&original).expect("request serializes");
        let decoded: ServiceRequest = serde_json::from_str(&encoded).expect("request deserializes");
        assert_eq!(decoded, original);
        assert!(decoded.validate().is_ok());
    }
    #[test]
    fn response_must_match_request_version_and_id() {
        let request = request(ServiceCommand::GetStatus);
        let mut response = ServiceResponse {
            protocol_version: PROTOCOL_VERSION,
            request_id: request.request_id,
            result: ServiceResult::Status {
                state: "ready".into(),
            },
        };
        assert_eq!(response.validate_for(&request), Ok(()));
        response.request_id += 1;
        assert_eq!(
            response.validate_for(&request),
            Err(ProtocolError::MismatchedRequestId {
                expected: 7,
                actual: 8
            })
        );
        response.request_id = request.request_id;
        response.protocol_version += 1;
        assert_eq!(
            response.validate_for(&request),
            Err(ProtocolError::UnsupportedVersion(PROTOCOL_VERSION + 1))
        );
    }

    #[test]
    fn invalid_request_cannot_be_validated_by_a_response() {
        let mut request = request(ServiceCommand::ObserveProcess { process_id: 0 });
        let response = ServiceResponse {
            protocol_version: PROTOCOL_VERSION,
            request_id: request.request_id,
            result: ServiceResult::Ok,
        };
        assert_eq!(
            response.validate_for(&request),
            Err(ProtocolError::InvalidProcessId)
        );
        request.request_id = 0;
        assert_eq!(
            response.validate_for(&request),
            Err(ProtocolError::InvalidRequestId)
        );
    }
}
