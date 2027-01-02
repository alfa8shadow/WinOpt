//! Optional device-wide NVIDIA observations. Never infer a limit from temperature alone.
use nvml_wrapper::{
    Nvml,
    bitmasks::device::ThrottleReasons as Reasons,
    enum_wrappers::device::{Clock, TemperatureSensor},
};
use serde::Serialize;

#[derive(Default, Debug, Serialize)]
pub struct Reading {
    elapsed_s: f64,
    temperature_c: Option<u32>,
    graphics_mhz: Option<u32>,
    utilization_percent: Option<u32>,
    thermal_limit: Option<bool>,
    power_cap: Option<bool>,
}

#[derive(Default, Debug, Serialize)]
pub struct DeviceReport {
    pub name: String,
    pub readings: Vec<Reading>,
    pub peak_temperature_c: Option<u32>,
    pub peak_utilization_percent: Option<u32>,
    pub thermal_samples: usize,
    pub thermal_observed: usize,
    pub power_cap_samples: usize,
    pub power_cap_observed: usize,
}

impl DeviceReport {
    fn push(&mut self, r: Reading) {
        self.peak_temperature_c = self.peak_temperature_c.max(r.temperature_c);
        self.peak_utilization_percent = self.peak_utilization_percent.max(r.utilization_percent);
        if let Some(active) = r.thermal_limit {
            self.thermal_observed += 1;
            self.thermal_samples += usize::from(active);
        }
        if let Some(active) = r.power_cap {
            self.power_cap_observed += 1;
            self.power_cap_samples += usize::from(active);
        }
        self.readings.push(r);
    }
}

struct Adapter {
    uuid: String,
    supported: Option<Reasons>,
    report: DeviceReport,
}

pub struct Monitor {
    nvml: Nvml,
    adapters: Vec<Adapter>,
}

fn flag(supported: Option<Reasons>, current: Option<Reasons>, mask: Reasons) -> Option<bool> {
    let available = supported? & mask;
    if available.is_empty() {
        return None;
    }
    Some(current?.intersects(available))
}

impl Monitor {
    pub fn open() -> Option<Self> {
        let nvml = Nvml::init().ok()?;
        let adapters = (0..nvml.device_count().ok()?)
            .filter_map(|index| {
                let device = nvml.device_by_index(index).ok()?;
                Some(Adapter {
                    uuid: device.uuid().ok()?,
                    supported: device.supported_throttle_reasons().ok(),
                    report: DeviceReport {
                        name: device.name().ok()?,
                        ..Default::default()
                    },
                })
            })
            .collect::<Vec<_>>();
        (!adapters.is_empty()).then_some(Self { nvml, adapters })
    }

    pub fn sample(&mut self, elapsed_s: f64) {
        for adapter in &mut self.adapters {
            let mut r = Reading {
                elapsed_s,
                ..Default::default()
            };
            if let Ok(device) = self.nvml.device_by_uuid(adapter.uuid.as_str()) {
                r.temperature_c = device.temperature(TemperatureSensor::Gpu).ok();
                r.graphics_mhz = device.clock_info(Clock::Graphics).ok();
                r.utilization_percent = device.utilization_rates().ok().map(|u| u.gpu);
                let current = device.current_throttle_reasons().ok();
                r.thermal_limit = flag(
                    adapter.supported,
                    current,
                    Reasons::HW_THERMAL_SLOWDOWN | Reasons::SW_THERMAL_SLOWDOWN,
                );
                r.power_cap = flag(adapter.supported, current, Reasons::SW_POWER_CAP);
            }
            adapter.report.push(r);
        }
    }

    pub fn finish(self) -> Vec<DeviceReport> {
        self.adapters.into_iter().map(|a| a.report).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_or_unsupported_reasons_are_not_negative_observations() {
        let thermal = Reasons::HW_THERMAL_SLOWDOWN | Reasons::SW_THERMAL_SLOWDOWN;
        let active = Some(Reasons::SW_THERMAL_SLOWDOWN);
        assert_eq!(flag(Some(Reasons::SW_POWER_CAP), active, thermal), None);
        assert_eq!(flag(Some(thermal), None, thermal), None);
        assert_eq!(flag(Some(thermal), active, thermal), Some(true));
        assert_eq!(
            flag(Some(thermal), Some(Reasons::SW_POWER_CAP), thermal),
            Some(false)
        );
    }
    #[test]
    fn temperature_alone_does_not_count_as_throttling() {
        let mut report = DeviceReport::default();
        for (t, flag) in [(95, None), (85, Some(false)), (80, Some(true))] {
            report.push(Reading {
                temperature_c: Some(t),
                thermal_limit: flag,
                ..Default::default()
            });
        }
        assert_eq!(report.peak_temperature_c, Some(95));
        assert_eq!((report.thermal_samples, report.thermal_observed), (1, 2));
        assert_eq!(report.power_cap_observed, 0);
    }
}
