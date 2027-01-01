//! On-demand device check. No process enumeration, host identifiers, network,
//! registry writes or persistent diagnostics. Missing readings stay unknown.
use anyhow::Result;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use sysinfo::System;

#[derive(Default, Clone, Copy)]
struct Power {
    supply: Option<&'static str>,
    battery: Option<&'static str>,
    charge: Option<u8>,
    saver: Option<bool>,
    balanced: Option<bool>,
    epp: Option<u8>,
}

#[cfg(windows)]
fn source() -> Option<&'static str> {
    use windows::System::Power::{PowerManager, PowerSupplyStatus};
    match PowerManager::PowerSupplyStatus().ok() {
        Some(PowerSupplyStatus::Adequate) => Some("adequate"),
        Some(PowerSupplyStatus::Inadequate) => Some("inadequate"),
        Some(PowerSupplyStatus::NotPresent) => Some("absent"),
        _ => None,
    }
}
#[cfg(not(windows))]
fn source() -> Option<&'static str> {
    None
}

// Sample alongside existing observations, without a dedicated polling thread.
#[derive(Default)]
pub(super) struct SupplyTrace {
    first: Option<&'static str>,
    changed: bool,
    missing: bool,
    count: usize,
}
impl SupplyTrace {
    pub(super) fn sample(&mut self) {
        self.observe(source());
    }
    fn observe(&mut self, source: Option<&'static str>) {
        self.count += 1;
        if let Some(value) = source {
            self.changed |= *self.first.get_or_insert(value) != value;
        } else {
            self.missing = true;
        }
    }
    pub(super) fn changed(&self) -> bool {
        self.changed
    }
    pub(super) fn report(&self) -> Value {
        let state = if self.changed {
            "changed"
        } else if self.missing || self.count < 2 {
            "unknown"
        } else {
            self.first.unwrap_or("unknown")
        };
        json!({"state":state,"samples":self.count})
    }
}

#[cfg(windows)]
fn power() -> Power {
    use windows::System::Power::{BatteryStatus, EnergySaverStatus, PowerManager};
    let supply = source();
    let battery = match PowerManager::BatteryStatus().ok() {
        Some(BatteryStatus::Charging) => Some("charging"),
        Some(BatteryStatus::Discharging) => Some("discharging"),
        Some(BatteryStatus::Idle) => Some("idle"),
        Some(BatteryStatus::NotPresent) => Some("absent"),
        _ => None,
    };
    let charge = if matches!(battery, Some("charging" | "discharging" | "idle")) {
        PowerManager::RemainingChargePercent()
            .ok()
            .and_then(|v| u8::try_from(v).ok())
            .filter(|v| *v <= 100)
    } else {
        None
    };
    let saver = match PowerManager::EnergySaverStatus().ok() {
        Some(EnergySaverStatus::On) => Some(true),
        Some(EnergySaverStatus::Off | EnergySaverStatus::Disabled) => Some(false),
        _ => None,
    };
    let balanced = winopt_power::active_guid()
        .ok()
        .map(|g| g.eq_ignore_ascii_case(winopt_power::BALANCED_GUID));
    let epp = if balanced == Some(true) {
        winopt_power::epp::read().ok()
    } else {
        None
    };
    Power {
        supply,
        battery,
        charge,
        saver,
        balanced,
        epp,
    }
}
#[cfg(not(windows))]
fn power() -> Power {
    Power::default()
}

fn condition(before: Power, after: Power) -> &'static str {
    if before.supply != after.supply
        || before.balanced != after.balanced
        || before.epp != after.epp
        || before.saver != after.saver
    {
        return "changed";
    }
    match after.supply {
        Some("inadequate") => "weak_supply",
        Some("absent") => "no_ac",
        Some("adequate") if after.battery == Some("discharging") => "discharging_on_ac",
        Some("adequate") if after.balanced == Some(false) => "other_plan",
        Some("adequate") if after.balanced == Some(true) && after.epp.is_some_and(|v| v <= 100) => {
            if after.saver == Some(true) {
                "saver_on"
            } else {
                "ac_balanced"
            }
        }
        _ => "unknown",
    }
}

#[cfg(windows)]
fn system_times() -> Option<[u64; 3]> {
    let (idle, kernel, user) = winsafe::GetSystemTimes().ok()?;
    Some([idle.into(), kernel.into(), user.into()])
}

// GetSystemTimes includes idle ticks in kernel time. Above 64 processors
// the result only represents the caller's primary processor group.
#[cfg(any(windows, test))]
fn busy_percent(start: [u64; 3], end: [u64; 3]) -> Option<f32> {
    let idle = end[0].checked_sub(start[0])?;
    let kernel = end[1].checked_sub(start[1])?;
    let user = end[2].checked_sub(start[2])?;
    let total = kernel.checked_add(user)?;
    if total == 0 || idle > kernel {
        return None;
    }
    Some((100.0 * (total - idle) as f64 / total as f64) as f32)
}

#[test]
fn kernel_ticks_include_idle() {
    assert_eq!(busy_percent([5, 10, 1], [80, 90, 21]), Some(25.0));
    assert_eq!(busy_percent([5, 10, 1], [5, 10, 1]), None);
    assert_eq!(busy_percent([5, 10, 1], [2, 15, 2]), None);
    assert_eq!(busy_percent([0; 3], [8, 7, 9]), None);
}

pub fn check() -> Result<Value> {
    let before = power();
    let mut system = System::new()?;
    system.refresh_cpu_usage();
    #[cfg(windows)]
    let ticks = system_times();
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    system.refresh_cpu_usage();
    let elapsed = start.elapsed().as_secs_f64();
    #[cfg(windows)]
    let usage = ticks
        .zip(system_times())
        .and_then(|(a, b)| busy_percent(a, b));
    system.refresh_memory();
    let total = system.total_memory();
    let available = system.available_memory();
    let cpu = system.global_cpu_usage();
    let threads = system.cpus().len();
    let cpu = (threads > 0 && (0.0..=100.0).contains(&cpu)).then_some(cpu);
    #[cfg(windows)]
    let cpu = if (1..=64).contains(&threads) {
        usage.or(cpu.filter(|v| *v > 0.))
    } else {
        cpu
    };
    let after = power();
    let topology = winopt_cpu::topology_summary().ok().map(|t| {
        json!({
            "cores":t.physical_cores, "threads":t.logical_processors,
            "smt_cores":t.smt_cores, "groups":t.groups,"classes":t.efficiency_classes
        })
    });
    Ok(json!({
        "cpu_sets":topology,
        "balanced_ac_boost":winopt_power::boost::read().ok(),
        "schema":"winopt-device-v1",
        "cpu_interval_s":elapsed,
        "cpu_topology":winopt_cpu::CpuTopology::detect(threads),
        "cpu_percent":cpu,
        "logical_processors":(threads>0).then_some(threads),
        "ram_bytes":(total>0).then_some(total),
        "available_bytes":(total>0 && available<=total).then_some(available),
        "external_supply":after.supply,
        "battery":after.battery,
        "charge_percent":after.charge,
        "energy_saver":after.saver,
        "balanced_active":after.balanced,
        "balanced_ac_epp":after.epp,
        "power_check":condition(before,after)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_short_power_changes_and_incomplete_coverage() {
        let mut trace = SupplyTrace::default();
        trace.observe(Some("adequate"));
        assert_eq!(trace.report()["state"], "unknown");
        trace.observe(Some("adequate"));
        assert_eq!(trace.report()["state"], "adequate");
        trace.observe(None);
        assert_eq!(trace.report()["state"], "unknown");
        trace.observe(Some("inadequate"));
        trace.observe(Some("adequate"));
        assert!(trace.changed());
        assert_eq!(trace.report(), json!({"state":"changed","samples":5}));
    }
    #[test]
    fn distinguish_unavailable_supply_and_changing_conditions() {
        let base = Power {
            supply: Some("adequate"),
            balanced: Some(true),
            epp: Some(33),
            ..Default::default()
        };
        assert_eq!(condition(base, base), "ac_balanced");
        for (p, reason) in [
            (
                Power {
                    supply: None,
                    ..base
                },
                "unknown",
            ),
            (
                Power {
                    supply: Some("absent"),
                    ..base
                },
                "no_ac",
            ),
            (
                Power {
                    supply: Some("inadequate"),
                    ..base
                },
                "weak_supply",
            ),
            (
                Power {
                    battery: Some("discharging"),
                    ..base
                },
                "discharging_on_ac",
            ),
            (
                Power {
                    saver: Some(true),
                    ..base
                },
                "saver_on",
            ),
            (
                Power {
                    balanced: Some(false),
                    ..base
                },
                "other_plan",
            ),
            (Power { epp: None, ..base }, "unknown"),
        ] {
            assert_eq!(condition(p, p), reason);
            if p.battery.is_none() {
                assert_eq!(condition(base, p), "changed");
            }
        }
        assert_eq!(
            condition(
                base,
                Power {
                    epp: Some(80),
                    ..base
                }
            ),
            "changed"
        );
    }
}
