use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskInventory {
    pub path: String,
    pub name: String,
    pub enabled: Option<bool>,
    pub state: TaskState,
    pub next_run_time: Option<String>,
    pub observed_at_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Ready,
    Running,
    Disabled,
    Queued,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskInventoryResult {
    pub tasks: Vec<ScheduledTaskInventory>,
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

pub trait ScheduledTaskProbe {
    fn enumerate(&self) -> Result<ScheduledTaskInventoryResult, SchedulerProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum SchedulerProbeError {
    #[error("scheduled task inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("scheduled task inventory is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_task_inventory_keeps_unknown_fields_optional() {
        let task = ScheduledTaskInventory {
            path: r"\Microsoft\Windows\Example".to_owned(),
            name: "Example".to_owned(),
            enabled: None,
            state: TaskState::Unknown,
            next_run_time: None,
            observed_at_unix_ms: None,
        };
        assert_eq!(task.enabled, None);
        assert_eq!(task.state, TaskState::Unknown);
    }
}
