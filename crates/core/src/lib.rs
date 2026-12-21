use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingState {
    Unsupported,
    Unchanged,
    Prepared,
    Applied,
    Verified,
    PendingReboot,
    Committed,
    RollbackRequired,
    RolledBack,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    I64(i64),
    U64(u64),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub setting_id: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingMeta {
    pub id: String,
    pub category: String,
    pub reboot_required: bool,
    pub risk: RiskLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Safe,
    Moderate,
    Advanced,
    Security,
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("invalid setting state: {0}")]
    InvalidState(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_state_round_trips_through_json() {
        let state = SettingState::PendingReboot;
        let json =
            serde_json::to_string(&state).expect("serializing a setting state should succeed");
        let decoded: SettingState =
            serde_json::from_str(&json).expect("deserializing a setting state should succeed");
        assert_eq!(state, decoded);
    }
}
