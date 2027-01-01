pub mod limits;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphics_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_mw: Option<u32>,
    pub unsupported_metrics: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuProbeResult {
    Available(Vec<GpuSample>),
    Unavailable { reason: String },
    Unsupported { reason: String },
}

/// Keeps the NVML session alive and inventories all video adapters once.
/// NVIDIA metrics are refreshed from NVML; other vendors remain visible with
/// unsupported metrics explicitly marked instead of being assigned estimates.
pub struct GpuSampler {
    nvml: Option<Nvml>,
    nvml_failure: Option<String>,
    wmi_inventory: Option<Vec<GpuSample>>,
    wmi_failure: Option<String>,
}

impl GpuSampler {
    pub fn new() -> Self {
        let (nvml, nvml_failure) = match Nvml::init() {
            Ok(nvml) => (Some(nvml), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let wmi_inventory = probe_wmi().filter(|adapters| !adapters.is_empty());
        let wmi_failure = wmi_inventory
            .is_none()
            .then(|| "Windows video-adapter inventory is unavailable".to_owned());

        Self {
            nvml,
            nvml_failure,
            wmi_inventory,
            wmi_failure,
        }
    }

    /// Release the driver session during pauses. Keep the static WMI inventory.
    pub fn suspend(&mut self) {
        self.nvml = None;
        self.nvml_failure = None;
    }

    pub fn sample(&mut self) -> GpuProbeResult {
        if self.nvml.is_none() && self.nvml_failure.is_none() {
            match Nvml::init() {
                Ok(nvml) => self.nvml = Some(nvml),
                Err(error) => self.nvml_failure = Some(error.to_string()),
            }
        }
        let mut adapters = self.wmi_inventory.clone().unwrap_or_default();

        if let Some(nvml) = &self.nvml
            && let GpuProbeResult::Available(measured) = probe_with_nvml(nvml)
        {
            merge_gpu_samples(&mut adapters, measured);
        }

        if !adapters.is_empty() {
            adapters.sort_by(|left, right| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            });
            return GpuProbeResult::Available(adapters);
        }

        if let Some(reason) = &self.nvml_failure {
            return GpuProbeResult::Unavailable {
                reason: format!(
                    "NVML initialization failed ({reason}); {}",
                    self.wmi_failure
                        .as_deref()
                        .unwrap_or("no Windows adapter inventory was returned")
                ),
            };
        }

        if let Some(reason) = &self.wmi_failure {
            return GpuProbeResult::Unsupported {
                reason: format!("NVML did not report a usable GPU; {reason}"),
            };
        }

        GpuProbeResult::Unsupported {
            reason: "No supported GPU provider returned an adapter".to_owned(),
        }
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

    let samples: Vec<_> = (0..device_count)
        .filter_map(|index| probe_nvml_device(nvml, index))
        .collect();
    if samples.is_empty() {
        GpuProbeResult::Unavailable {
            reason: "NVML found NVIDIA devices but could not read any device names".to_owned(),
        }
    } else {
        GpuProbeResult::Available(samples)
    }
}

fn probe_nvml_device(nvml: &Nvml, index: u32) -> Option<GpuSample> {
    let device = nvml.device_by_index(index).ok()?;
    let name = device.name().ok()?;
    let mut unsupported_metrics = Vec::new();

    let utilization_percent = match device.utilization_rates() {
        Ok(Utilization { gpu, .. }) => Some(gpu),
        Err(NvmlError::NotSupported | NvmlError::NoData) => {
            unsupported_metrics.push("utilization_percent".to_owned());
            None
        }
        Err(_) => {
            unsupported_metrics.push("utilization_percent".to_owned());
            None
        }
    };

    let memory = match device.memory_info() {
        Ok(memory) => Some(GpuMemorySample {
            total_bytes: memory.total,
            used_bytes: Some(memory.used),
        }),
        Err(_) => {
            unsupported_metrics.push("memory".to_owned());
            None
        }
    };

    let temperature_celsius = match device.temperature(TemperatureSensor::Gpu) {
        Ok(temperature) => Some(temperature),
        Err(_) => {
            unsupported_metrics.push("temperature_celsius".to_owned());
            None
        }
    };

    Some(GpuSample {
        name,
        vendor: GpuVendor::Nvidia,
        utilization_percent,
        memory,
        temperature_celsius,
        graphics_mhz: device
            .clock_info(nvml_wrapper::enum_wrappers::device::Clock::Graphics)
            .ok(),
        memory_mhz: device
            .clock_info(nvml_wrapper::enum_wrappers::device::Clock::Memory)
            .ok(),
        power_mw: device.power_usage().ok(),
        unsupported_metrics,
    })
}

fn merge_gpu_samples(inventory: &mut Vec<GpuSample>, measured: Vec<GpuSample>) {
    for mut sample in measured {
        if let Some(existing) = inventory
            .iter_mut()
            .find(|adapter| adapter.name.eq_ignore_ascii_case(&sample.name))
        {
            if sample.memory.is_none() {
                sample.memory = existing.memory.clone();
            }
            if sample.utilization_percent.is_some() {
                sample
                    .unsupported_metrics
                    .retain(|metric| metric != "utilization_percent");
            }
            if sample.temperature_celsius.is_some() {
                sample
                    .unsupported_metrics
                    .retain(|metric| metric != "temperature_celsius");
            }
            if sample.memory.is_some() {
                sample
                    .unsupported_metrics
                    .retain(|metric| metric != "memory");
            }
            *existing = sample;
        } else {
            inventory.push(sample);
        }
    }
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

fn probe_wmi() -> Option<Vec<GpuSample>> {
    let script = "Get-CimInstance -ClassName Win32_VideoController | Select-Object Name,AdapterRAM,DriverVersion,Status,ConfigManagerErrorCode,CurrentHorizontalResolution,CurrentVerticalResolution,CurrentRefreshRate | ConvertTo-Json -Compress -Depth 3";
    let mut command = std::process::Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let adapters = parse_wmi_adapters(&value);
    (!adapters.is_empty()).then_some(adapters)
}

fn parse_wmi_adapters(value: &serde_json::Value) -> Vec<GpuSample> {
    let items: Vec<&serde_json::Value> = match value {
        serde_json::Value::Array(items) => items.iter().collect(),
        serde_json::Value::Object(_) => vec![value],
        _ => return Vec::new(),
    };

    items
        .into_iter()
        .filter_map(|item| {
            let name = item.get("Name")?.as_str()?.trim();
            if name.is_empty() {
                return None;
            }

            // Win32_VideoController.AdapterRAM is a 32-bit field; the maximum
            // value is a common overflow sentinel on adapters with >4 GiB VRAM.
            let adapter_ram = item
                .get("AdapterRAM")
                .and_then(serde_json::Value::as_u64)
                .filter(|bytes| *bytes > 0 && *bytes < u32::MAX as u64);
            let memory = adapter_ram.map(|total_bytes| GpuMemorySample {
                total_bytes,
                used_bytes: None,
            });
            let mut unsupported_metrics = vec![
                "utilization_percent".to_owned(),
                "temperature_celsius".to_owned(),
            ];
            if memory.is_none() {
                unsupported_metrics.push("memory".to_owned());
            }

            Some(GpuSample {
                name: name.to_owned(),
                vendor: gpu_vendor_from_name(name),
                utilization_percent: None,
                memory,
                temperature_celsius: None,
                graphics_mhz: None,
                memory_mhz: None,
                power_mw: None,
                unsupported_metrics,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(name: &str, vendor: GpuVendor) -> GpuSample {
        GpuSample {
            name: name.to_owned(),
            vendor,
            utilization_percent: None,
            memory: None,
            temperature_celsius: None,
            graphics_mhz: None,
            memory_mhz: None,
            power_mw: None,
            unsupported_metrics: vec![
                "utilization_percent".to_owned(),
                "temperature_celsius".to_owned(),
                "memory".to_owned(),
            ],
        }
    }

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
    fn wmi_inventory_parses_all_adapters_including_hybrid_graphics() {
        let value = serde_json::json!([
            {"Name":"Intel(R) UHD Graphics","AdapterRAM":1073741824_u64},
            {"Name":"NVIDIA GeForce RTX","AdapterRAM":4294967295_u64},
            {"Name":"AMD Radeon","AdapterRAM":2147483648_u64}
        ]);
        let adapters = parse_wmi_adapters(&value);

        assert_eq!(adapters.len(), 3);
        assert_eq!(adapters[0].vendor, GpuVendor::Intel);
        assert_eq!(adapters[1].vendor, GpuVendor::Nvidia);
        assert_eq!(adapters[2].vendor, GpuVendor::Amd);
        assert_eq!(adapters[1].memory, None);
        assert!(
            adapters[1]
                .unsupported_metrics
                .contains(&"memory".to_owned())
        );
    }

    #[test]
    fn wmi_inventory_accepts_a_single_adapter_object() {
        let value = serde_json::json!({
            "Name":"Intel UHD Graphics",
            "AdapterRAM":1073741824_u64
        });
        let adapters = parse_wmi_adapters(&value);

        assert_eq!(adapters.len(), 1);
        assert_eq!(adapters[0].vendor, GpuVendor::Intel);
    }

    #[test]
    fn nvml_metrics_enrich_matching_adapter_without_dropping_igpu() {
        let mut inventory = vec![
            gpu("Intel(R) UHD Graphics", GpuVendor::Intel),
            GpuSample {
                name: "NVIDIA GeForce RTX".to_owned(),
                vendor: GpuVendor::Nvidia,
                utilization_percent: None,
                memory: Some(GpuMemorySample {
                    total_bytes: 8 * 1024 * 1024 * 1024,
                    used_bytes: None,
                }),
                temperature_celsius: None,
                graphics_mhz: None,
                memory_mhz: None,
                power_mw: None,
                unsupported_metrics: vec![
                    "utilization_percent".to_owned(),
                    "temperature_celsius".to_owned(),
                ],
            },
        ];
        let measured = vec![GpuSample {
            name: "NVIDIA GeForce RTX".to_owned(),
            vendor: GpuVendor::Nvidia,
            utilization_percent: Some(67),
            memory: Some(GpuMemorySample {
                total_bytes: 8 * 1024 * 1024 * 1024,
                used_bytes: Some(4 * 1024 * 1024 * 1024),
            }),
            temperature_celsius: Some(65),
            graphics_mhz: None,
            memory_mhz: None,
            power_mw: None,
            unsupported_metrics: Vec::new(),
        }];

        merge_gpu_samples(&mut inventory, measured);

        assert_eq!(inventory.len(), 2);
        assert_eq!(inventory[0].name, "Intel(R) UHD Graphics");
        assert_eq!(inventory[0].utilization_percent, None);
        assert_eq!(inventory[1].utilization_percent, Some(67));
        assert_eq!(inventory[1].temperature_celsius, Some(65));
        assert_eq!(
            inventory[1]
                .memory
                .as_ref()
                .and_then(|memory| memory.used_bytes),
            Some(4 * 1024 * 1024 * 1024)
        );
        assert!(
            !inventory[1]
                .unsupported_metrics
                .contains(&"utilization_percent".to_owned())
        );
    }

    #[test]
    fn gpu_samples_are_serializable_without_synthetic_values() {
        let samples = vec![gpu("Intel UHD", GpuVendor::Intel)];
        let json = serde_json::to_string(&GpuProbeResult::Available(samples.clone()))
            .expect("GPU samples serialize");
        let decoded: GpuProbeResult = serde_json::from_str(&json).expect("GPU samples deserialize");
        assert_eq!(decoded, GpuProbeResult::Available(samples));
    }

    #[test]
    fn missing_nvml_runtime_is_reported_as_unavailable() {
        let result = unavailable(NvmlError::LibraryNotFound);

        assert!(matches!(
            result,
            GpuProbeResult::Unavailable { ref reason } if reason.contains("shared library")
        ));
    }
}
