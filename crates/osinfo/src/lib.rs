use serde::{Deserialize, Serialize};
use sysinfo::System;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsReport {
    pub name: String,
    pub version: Option<String>,
    pub kernel: Option<String>,
    pub host_name: Option<String>,
    pub architecture: Option<String>,
}

impl OsReport {
    pub fn detect() -> Self {
        Self {
            name: match System::name() {
                Ok(name) => name,
                Err(_) => "Unknown".to_string(),
            },
            version: System::os_version().ok(),
            kernel: System::kernel_version().ok(),
            host_name: System::host_name().ok(),
            architecture: Some(std::env::consts::ARCH.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_report_has_a_name() {
        let report = OsReport::detect();
        assert!(!report.name.is_empty());
    }
}
