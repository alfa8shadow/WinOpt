use serde::{Deserialize, Serialize};
use std::{thread, time::Duration};
use sysinfo::System;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuSample {
    pub usage_percent: f32,
    pub logical_processors: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySample {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub cpu: CpuSample,
    pub memory: MemorySample,
}

#[derive(Debug, thiserror::Error)]
pub enum TelemetryError {
    #[error("failed to initialize system telemetry: {0}")]
    SystemInitialization(#[from] sysinfo::Error),
    #[error("system telemetry did not report any logical processors")]
    NoCpuData,
    #[error("system telemetry reported invalid CPU usage: {0}")]
    InvalidCpuUsage(f32),
}

pub fn sample() -> Result<TelemetrySample, TelemetryError> {
    let mut system = System::new()?;
    system.refresh_cpu_all();
    thread::sleep(Duration::from_millis(200));
    system.refresh_cpu_all();
    system.refresh_memory();

    let logical_processors = system.cpus().len();
    if logical_processors == 0 {
        return Err(TelemetryError::NoCpuData);
    }

    let usage_percent = system.global_cpu_usage();
    if !usage_percent.is_finite() {
        return Err(TelemetryError::InvalidCpuUsage(usage_percent));
    }

    Ok(TelemetrySample {
        cpu: CpuSample {
            usage_percent,
            logical_processors,
        },
        memory: MemorySample {
            total_bytes: system.total_memory(),
            available_bytes: system.available_memory(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_samples_are_serializable() {
        let sample = TelemetrySample {
            cpu: CpuSample {
                usage_percent: 12.5,
                logical_processors: 8,
            },
            memory: MemorySample {
                total_bytes: 16_000,
                available_bytes: 8_000,
            },
        };

        let json = serde_json::to_string(&sample).expect("sample should serialize");
        let decoded: TelemetrySample =
            serde_json::from_str(&json).expect("sample should deserialize");

        assert_eq!(decoded, sample);
    }

    #[test]
    fn sampling_returns_live_cpu_and_memory_values() {
        let sample = sample().expect("system should provide CPU and memory telemetry");
        assert!(sample.cpu.usage_percent.is_finite());
        assert!(sample.cpu.logical_processors > 0);
        assert!(sample.memory.total_bytes > 0);
        assert!(sample.memory.available_bytes <= sample.memory.total_bytes);
    }
}
