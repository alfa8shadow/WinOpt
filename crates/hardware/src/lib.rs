use serde::{Deserialize, Serialize};
use sysinfo::System;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuReport {
    pub name: String,
    pub vendor: String,
    pub logical_processors: usize,
    pub physical_cores: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryReport {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareReport {
    pub cpu: CpuReport,
    pub memory: MemoryReport,
}

impl HardwareReport {
    pub fn detect() -> Self {
        match System::new() {
            Ok(mut system) => {
                system.refresh_cpu_all();
                system.refresh_memory();

                let cpu_name = system
                    .cpus()
                    .first()
                    .map(|cpu| cpu.brand())
                    .unwrap_or("Unknown")
                    .trim()
                    .to_string();
                let cpu_vendor = system
                    .cpus()
                    .first()
                    .map(|cpu| cpu.vendor_id())
                    .unwrap_or("Unknown")
                    .trim()
                    .to_string();

                Self {
                    cpu: CpuReport {
                        name: cpu_name,
                        vendor: cpu_vendor,
                        logical_processors: system.cpus().len(),
                        physical_cores: System::physical_core_count().ok(),
                    },
                    memory: MemoryReport {
                        total_bytes: system.total_memory(),
                        available_bytes: system.available_memory(),
                    },
                }
            }
            Err(_) => Self {
                cpu: CpuReport {
                    name: "Unknown".to_string(),
                    vendor: "Unknown".to_string(),
                    logical_processors: 0,
                    physical_cores: None,
                },
                memory: MemoryReport {
                    total_bytes: 0,
                    available_bytes: 0,
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_report_is_serializable() {
        let report = HardwareReport::detect();
        let json = serde_json::to_string(&report).expect("hardware report should serialize");
        assert!(json.contains("\"cpu\""));
        assert!(json.contains("\"memory\""));
    }
}
