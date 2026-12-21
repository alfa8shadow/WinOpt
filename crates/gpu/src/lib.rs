use nvml_wrapper::{
    Nvml, enum_wrappers::device::TemperatureSensor, error::NvmlError,
    struct_wrappers::device::Utilization,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuMemorySample {
    pub total_bytes: u64,
    pub used_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuSample {
    pub name: String,
    pub vendor: GpuVendor,
    pub utilization_percent: Option<u32>,
    pub memory: Option<GpuMemorySample>,
    pub temperature_celsius: Option<u32>,
    pub unsupported_metrics: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuProbeResult {
    Available(GpuSample),
    Unavailable { reason: String },
    Unsupported { reason: String },
}

/// Keeps the NVML session alive and caches the Windows adapter inventory.
/// NVML metrics are sampled on demand; the slower WMI fallback is initialized
/// once when no usable NVML provider is available.
pub struct GpuSampler {
    nvml: Option<Nvml>,
    nvml_failure: String,
    fallback_result: Option<GpuProbeResult>,
}

impl GpuSampler {
    pub fn new() -> Self {
        match Nvml::init() {
            Ok(nvml) => Self {
                nvml: Some(nvml),
                nvml_failure: String::new(),
                fallback_result: None,
            },
            Err(error) => Self {
                nvml: None,
                nvml_failure: error.to_string(),
                fallback_result: None,
            },
        }
    }

    pub fn sample(&mut self) -> GpuProbeResult {
        if let Some(nvml) = &self.nvml {
            if let GpuProbeResult::Available(sample) = probe_with_nvml(nvml) {
                return GpuProbeResult::Available(sample);
            }
        }

        if self.fallback_result.is_none() {
            self.fallback_result = Some(probe_wmi().unwrap_or_else(|| {
                GpuProbeResult::Unavailable {
                    reason: if self.nvml_failure.is_empty() {
                        "NVML metrics and Windows adapter inventory are unavailable".to_owned()
                    } else {
                        format!(
                            "NVML initialization failed ({}); Windows adapter inventory is unavailable",
                            self.nvml_failure
                        )
                    },
                }
            }));
        }
        self.fallback_result
            .clone()
            .unwrap_or_else(|| GpuProbeResult::Unavailable {
                reason: "GPU providers returned no result".to_owned(),
            })
    }
}

impl Default for GpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

pub fn probe() -> GpuProbeResult {
    GpuSampler::new().sample()
}

fn probe_with_nvml(nvml: &Nvml) -> GpuProbeResult {

    let device_count = match nvml.device_count() {
        Ok(count) => count,
        Err(error) => return unavailable(error),
    };
    if device_count == 0 {
        return GpuProbeResult::Unsupported {
            reason: "NVML is available, but no NVIDIA GPU was found".to_owned(),
        };
    }

    let device = match nvml.device_by_index(0) {
        Ok(device) => device,
        Err(error) => return unavailable(error),
    };
    let name = match device.name() {
        Ok(name) => name,
        Err(error) => return unavailable(error),
    };

    let mut unsupported_metrics = Vec::new();
    let utilization_percent = match device.utilization_rates() {
        Ok(Utilization { gpu, .. }) => Some(gpu),
        Err(NvmlError::NotSupported | NvmlError::NoData) => {
            unsupported_metrics.push("utilization_percent".to_owned());
            None
        }
        Err(error) => return unavailable(error),
    };

    let memory = match device.memory_info() {
        Ok(memory) => Some(GpuMemorySample {
            total_bytes: memory.total,
            used_bytes: Some(memory.used),
        }),
        Err(NvmlError::NotSupported | NvmlError::NoData) => {
            unsupported_metrics.push("memory".to_owned());
            None
        }
        Err(error) => return unavailable(error),
    };

    let temperature_celsius = match device.temperature(TemperatureSensor::Gpu) {
        Ok(temperature) => Some(temperature),
        Err(NvmlError::NotSupported | NvmlError::NoData) => {
            unsupported_metrics.push("temperature_celsius".to_owned());
            None
        }
        Err(error) => return unavailable(error),
    };

    GpuProbeResult::Available(GpuSample {
        name,
        vendor: GpuVendor::Nvidia,
        utilization_percent,
        memory,
        temperature_celsius,
        unsupported_metrics,
    })
}

fn gpu_vendor_from_name(name: &str) -> GpuVendor {
    let lower = name.to_ascii_lowercase();
    if lower.contains("nvidia") || lower.contains("geforce") {
        GpuVendor::Nvidia
    } else if lower.contains("amd") || lower.contains("radeon") {
        GpuVendor::Amd
    } else if lower.contains("intel") {
        GpuVendor::Intel
    } else {
        GpuVendor::Other
    }
}

fn unavailable(error: NvmlError) -> GpuProbeResult {
    GpuProbeResult::Unavailable {
        reason: error.to_string(),
    }
}

fn probe_wmi() -> Option<GpuProbeResult> {
    let script = "Get-CimInstance -ClassName Win32_VideoController | Select-Object Name,AdapterRAM,DriverVersion,Status,ConfigManagerErrorCode,CurrentHorizontalResolution,CurrentVerticalResolution,CurrentRefreshRate | ConvertTo-Json -Compress -Depth 3";
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let adapters = match &value {
        serde_json::Value::Array(items) => items.as_slice(),
        serde_json::Value::Object(_) => std::slice::from_ref(&value),
        _ => return None,
    };
    let adapter = adapters.iter().find_map(|item| {
        item.get("Name")
            .and_then(|name| name.as_str())
            .map(|name| (item, name))
    })?;
    let (item, name) = adapter;
    let vendor = gpu_vendor_from_name(name);
    let adapter_ram = item
        .get("AdapterRAM")
        .and_then(|value| value.as_u64())
        .filter(|value| *value > 0);
    let memory = adapter_ram.map(|total| GpuMemorySample {
        total_bytes: total,
        used_bytes: None,
    });
    let mut unsupported_metrics = vec![
        "utilization_percent".to_owned(),
        "temperature_celsius".to_owned(),
    ];
    if memory.is_none() {
        unsupported_metrics.push("memory".to_owned());
    }
    let mut unsupported_with_memory = unsupported_metrics;
    unsupported_with_memory.retain(|metric| !(metric == "memory" && memory.is_some()));
    Some(GpuProbeResult::Available(GpuSample {
        name: name.to_owned(),
        vendor,
        utilization_percent: None,
        memory,
        temperature_celsius: None,
        unsupported_metrics: unsupported_with_memory,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_gpu_vendor_names() {
        assert_eq!(
            gpu_vendor_from_name("NVIDIA GeForce RTX"),
            GpuVendor::Nvidia
        );
        assert_eq!(gpu_vendor_from_name("AMD Radeon"), GpuVendor::Amd);
        assert_eq!(gpu_vendor_from_name("Intel(R) UHD"), GpuVendor::Intel);
        assert_eq!(gpu_vendor_from_name("Virtual Adapter"), GpuVendor::Other);
    }

    #[test]
    fn gpu_samples_are_serializable_without_synthetic_values() {
        let sample = GpuSample {
            name: "NVIDIA GPU".to_owned(),
            vendor: GpuVendor::Nvidia,
            utilization_percent: None,
            memory: None,
            temperature_celsius: None,
            unsupported_metrics: vec!["utilization_percent".to_owned()],
        };

        let json = serde_json::to_string(&sample).expect("sample should serialize");
        let decoded: GpuSample = serde_json::from_str(&json).expect("sample should deserialize");

        assert_eq!(decoded, sample);
        assert!(decoded.utilization_percent.is_none());
        assert!(decoded.memory.is_none());
        assert!(decoded.temperature_celsius.is_none());
    }

    #[test]
    fn missing_nvml_runtime_is_reported_as_unavailable() {
        let result = unavailable(NvmlError::LibraryNotFound);

        assert!(matches!(
            result,
            GpuProbeResult::Unavailable { ref reason } if reason.contains("shared library")
        ));
    }

    #[test]
    fn sampler_reuses_cached_wmi_inventory_between_samples() {
        let expected = GpuProbeResult::Available(GpuSample {
            name: "AMD Radeon".to_owned(),
            vendor: GpuVendor::Amd,
            utilization_percent: None,
            memory: None,
            temperature_celsius: None,
            unsupported_metrics: vec![
                "utilization_percent".to_owned(),
                "temperature_celsius".to_owned(),
                "memory".to_owned(),
            ],
        });
        let mut sampler = GpuSampler {
            nvml: None,
            nvml_failure: "NVML library not found".to_owned(),
            fallback_result: Some(expected.clone()),
        };

        assert_eq!(sampler.sample(), expected);
        assert_eq!(sampler.sample(), expected);
    }
}
