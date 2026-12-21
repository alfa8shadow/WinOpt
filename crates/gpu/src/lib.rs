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

pub fn probe() -> GpuProbeResult {
    match probe_with_nvml(Nvml::init()) {
        GpuProbeResult::Available(sample) => GpuProbeResult::Available(sample),
        GpuProbeResult::Unsupported { reason } => {
            probe_wmi().unwrap_or(GpuProbeResult::Unsupported { reason })
        }
        GpuProbeResult::Unavailable { .. } => probe_wmi().unwrap_or(GpuProbeResult::Unavailable {
            reason: "NVML and Windows video-adapter inventory are unavailable".to_owned(),
        }),
    }
}

fn probe_with_nvml(nvml: Result<Nvml, NvmlError>) -> GpuProbeResult {
    let nvml = match nvml {
        Ok(nvml) => nvml,
        Err(error) => return unavailable(error),
    };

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
        let result = probe_with_nvml(Err(NvmlError::LibraryNotFound));

        assert!(matches!(
            result,
            GpuProbeResult::Unavailable { ref reason } if reason.contains("shared library")
        ));
    }
}
