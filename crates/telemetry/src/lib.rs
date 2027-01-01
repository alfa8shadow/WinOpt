mod counter;
pub use counter::CpuCounter;
use serde::{Deserialize, Serialize};
use std::{
    thread,
    time::{Duration, Instant},
};
use sysinfo::{DiskRefreshKind, Disks, System};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuSample {
    pub usage_percent: f32,
    pub logical_processors: usize,
    pub per_core_usage_percent: Vec<f32>,
}
impl CpuSample {
    /// An all-zero vector cannot explain non-zero aggregate CPU time.
    /// Preserve the raw readings for diagnostics but never infer a distribution.
    pub fn visible_threads(&self) -> &[f32] {
        if self.usage_percent > 0. && self.per_core_usage_percent.iter().all(|v| *v == 0.) {
            &[]
        } else {
            &self.per_core_usage_percent
        }
    }
}
#[test]
fn distinguish_idle_from_missing_thread_counters() {
    let mut cpu = CpuSample {
        usage_percent: 0.,
        logical_processors: 2,
        per_core_usage_percent: vec![0., 0.],
    };
    assert_eq!(cpu.visible_threads().len(), 2);
    cpu.usage_percent = 7.;
    assert!(cpu.visible_threads().is_empty());
    cpu.per_core_usage_percent[1] = 14.;
    assert_eq!(cpu.visible_threads(), [0., 14.]);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySample {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub usage_percent: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskSample {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub read_bytes_per_second: f64,
    pub write_bytes_per_second: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub cpu: CpuSample,
    pub memory: MemorySample,
    pub disks: Vec<DiskSample>,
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

/// Holds the OS telemetry state between samples so CPU deltas are measured
/// without rebuilding sysinfo state or sleeping on the caller's thread.
const DISK_STORAGE_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

pub struct TelemetrySampler {
    counter: CpuCounter,
    system: System,
    disks: Disks,
    last_disk_refresh: Instant,
    last_storage_refresh: Instant,
}

impl TelemetrySampler {
    /// Last OS-reported clock for logical processor zero, without another refresh.
    pub fn first_cpu_frequency_mhz(&self) -> Option<u64> {
        self.system
            .cpus()
            .first()
            .map(|cpu| cpu.frequency())
            .filter(|mhz| *mhz > 0)
    }

    pub fn new() -> Result<Self, TelemetryError> {
        let mut system = System::new()?;
        system.refresh_cpu_all();
        system.refresh_memory();
        if system.cpus().is_empty() {
            return Err(TelemetryError::NoCpuData);
        }
        let now = Instant::now();
        let disks = Disks::new_with_refreshed_list_specifics(
            DiskRefreshKind::nothing().with_storage().with_io_usage(),
        )?;
        Ok(Self {
            counter: CpuCounter::start(),
            system,
            disks,
            last_disk_refresh: now,
            last_storage_refresh: now,
        })
    }

    /// Refreshes the current CPU and memory counters. Call at a steady cadence
    /// (roughly once every 1-3 seconds) for meaningful CPU utilization deltas.
    pub fn sample(&mut self) -> Result<TelemetrySample, TelemetryError> {
        let now = Instant::now();
        self.system.refresh_cpu_all();
        self.system.refresh_memory();

        let disk_elapsed_seconds = now
            .saturating_duration_since(self.last_disk_refresh)
            .as_secs_f64()
            .max(0.001);
        let refresh_storage = now.saturating_duration_since(self.last_storage_refresh)
            >= DISK_STORAGE_REFRESH_INTERVAL;
        let disk_refresh = if refresh_storage {
            DiskRefreshKind::nothing().with_storage().with_io_usage()
        } else {
            DiskRefreshKind::nothing().with_io_usage()
        };
        self.disks.refresh_specifics(true, disk_refresh);
        self.last_disk_refresh = now;
        if refresh_storage {
            self.last_storage_refresh = now;
        }

        let per_core_usage_percent: Vec<f32> =
            self.system.cpus().iter().map(|cpu| cpu.usage()).collect();
        if let Some(invalid) = per_core_usage_percent
            .iter()
            .copied()
            .find(|usage| !usage.is_finite())
        {
            return Err(TelemetryError::InvalidCpuUsage(invalid));
        }

        let logical_processors = per_core_usage_percent.len();
        if logical_processors == 0 {
            return Err(TelemetryError::NoCpuData);
        }

        let usage_percent = self
            .counter
            .sample(&self.system)
            .ok_or(TelemetryError::NoCpuData)?;
        if !usage_percent.is_finite() {
            return Err(TelemetryError::InvalidCpuUsage(usage_percent));
        }

        let total_bytes = self.system.total_memory();
        let used_bytes = self.system.used_memory().min(total_bytes);
        let usage_percent_memory = if total_bytes == 0 {
            0.0
        } else {
            (used_bytes as f64 / total_bytes as f64 * 100.0).clamp(0.0, 100.0) as f32
        };

        let mut disks: Vec<DiskSample> = self
            .disks
            .iter()
            .map(|disk| {
                let usage = disk.usage();
                let total_bytes = disk.total_space();
                let available_bytes = disk.available_space().min(total_bytes);
                DiskSample {
                    name: disk.name().to_string_lossy().into_owned(),
                    mount_point: disk.mount_point().display().to_string(),
                    file_system: disk.file_system().to_string_lossy().into_owned(),
                    total_bytes,
                    available_bytes,
                    read_bytes_per_second: usage.read_bytes as f64 / disk_elapsed_seconds,
                    write_bytes_per_second: usage.written_bytes as f64 / disk_elapsed_seconds,
                }
            })
            .collect();
        disks.sort_by(|left, right| left.mount_point.cmp(&right.mount_point));

        Ok(TelemetrySample {
            cpu: CpuSample {
                usage_percent: usage_percent.clamp(0.0, 100.0),
                logical_processors,
                per_core_usage_percent: per_core_usage_percent
                    .into_iter()
                    .map(|usage| usage.clamp(0.0, 100.0))
                    .collect(),
            },
            memory: MemorySample {
                total_bytes,
                used_bytes,
                available_bytes: self.system.available_memory(),
                usage_percent: usage_percent_memory,
            },
            disks,
        })
    }
}

/// Compatibility helper for one-off callers. Long-running applications should
/// retain a TelemetrySampler and call its sample() method on a worker thread.
pub fn sample() -> Result<TelemetrySample, TelemetryError> {
    let mut sampler = TelemetrySampler::new()?;
    thread::sleep(Duration::from_millis(200));
    sampler.sample()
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
                per_core_usage_percent: vec![10.0, 15.0, 20.0, 5.0, 10.0, 15.0, 20.0, 5.0],
            },
            memory: MemorySample {
                total_bytes: 16_000,
                used_bytes: 8_000,
                available_bytes: 8_000,
                usage_percent: 50.0,
            },
            disks: vec![DiskSample {
                name: "NVMe".to_owned(),
                mount_point: "C:\\".to_owned(),
                file_system: "NTFS".to_owned(),
                total_bytes: 1_000_000,
                available_bytes: 400_000,
                read_bytes_per_second: 2_000_000.0,
                write_bytes_per_second: 1_000_000.0,
            }],
        };

        let json = serde_json::to_string(&sample).expect("sample should serialize");
        let decoded: TelemetrySample =
            serde_json::from_str(&json).expect("sample should deserialize");

        assert_eq!(decoded, sample);
    }

    #[test]
    fn persistent_sampler_reports_per_core_and_memory_usage() {
        let mut sampler =
            TelemetrySampler::new().expect("system should provide CPU and memory telemetry");
        thread::sleep(Duration::from_millis(100));
        let sample = sampler
            .sample()
            .expect("sampler should refresh successfully");

        assert!(sample.cpu.usage_percent.is_finite());
        assert!(sample.cpu.logical_processors > 0);
        assert_eq!(
            sample.cpu.logical_processors,
            sample.cpu.per_core_usage_percent.len()
        );
        assert!(
            sample
                .cpu
                .per_core_usage_percent
                .iter()
                .all(|usage| usage.is_finite() && (0.0..=100.0).contains(usage))
        );
        assert!(sample.memory.total_bytes > 0);
        assert!(sample.memory.used_bytes <= sample.memory.total_bytes);
        assert!(sample.memory.available_bytes <= sample.memory.total_bytes);
        assert!((0.0..=100.0).contains(&sample.memory.usage_percent));
        for disk in sample.disks {
            assert!(disk.total_bytes >= disk.available_bytes);
            assert!(disk.read_bytes_per_second.is_finite());
            assert!(disk.write_bytes_per_second.is_finite());
            assert!(disk.read_bytes_per_second >= 0.0);
            assert!(disk.write_bytes_per_second >= 0.0);
            assert!(!disk.mount_point.trim().is_empty());
        }
    }

    #[test]
    fn one_shot_sampling_returns_live_cpu_and_memory_values() {
        let sample = sample().expect("system should provide CPU and memory telemetry");
        assert!(sample.cpu.usage_percent.is_finite());
        assert!(sample.cpu.logical_processors > 0);
        assert_eq!(
            sample.cpu.logical_processors,
            sample.cpu.per_core_usage_percent.len()
        );
        assert!(sample.memory.total_bytes > 0);
        assert!(sample.memory.used_bytes <= sample.memory.total_bytes);
        assert!(sample.memory.available_bytes <= sample.memory.total_bytes);
        for disk in sample.disks {
            assert!(disk.read_bytes_per_second.is_finite());
            assert!(disk.write_bytes_per_second.is_finite());
        }
    }
}

pub mod activity;

pub mod counters;
