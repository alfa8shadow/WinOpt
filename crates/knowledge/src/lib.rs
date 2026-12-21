use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateStatus {
    Implemented,
    Prototype,
    DocumentedNotImplemented,
    Blocked,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptimizationKnowledge {
    pub id: String,
    pub title: String,
    pub description: String,
    pub affected_components: Vec<String>,
    pub supported_windows: Vec<String>,
    pub cpu_families: Vec<String>,
    pub gpu_vendors: Vec<String>,
    pub hardware_requirements: Vec<String>,
    pub documented_purpose: String,
    pub possible_performance_effect: String,
    pub possible_regressions: Vec<String>,
    pub rollback_method: String,
    pub restart_required: bool,
    pub sources: Vec<TechnicalSource>,
    pub status: CandidateStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechnicalSource {
    pub title: String,
    pub organization: String,
    pub url: String,
}

pub fn built_in_knowledge() -> Vec<OptimizationKnowledge> {
    vec![
        OptimizationKnowledge {
            id: "power-plan-active-scheme".to_owned(),
            title: "Windows active power plan".to_owned(),
            description: "Switch among Windows-supported power schemes while preserving the exact original scheme.".to_owned(),
            affected_components: vec!["CPU".to_owned(), "Power management".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["NVIDIA".to_owned(), "AMD".to_owned(), "Intel".to_owned()],
            hardware_requirements: vec!["At least one power scheme available from powercfg".to_owned()],
            documented_purpose: "Allow Windows and OEM firmware to use an existing supported power policy.".to_owned(),
            possible_performance_effect: "Unknown without repeated measured captures.".to_owned(),
            possible_regressions: vec![
                "Changed fan, temperature or sustained clock behavior".to_owned(),
                "Higher power consumption".to_owned(),
            ],
            rollback_method: "Restore the exact GUID previously reported by powercfg.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "powercfg command-line options".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows-hardware/design/device-experiences/powercfg-command-line-options".to_owned(),
            }],
            status: CandidateStatus::Implemented,
        },
        OptimizationKnowledge {
            id: "game-dvr-app-capture-enabled".to_owned(),
            title: "Game DVR application capture registry value".to_owned(),
            description: "Documented Windows Game DVR application capture flag, existing only as an individually measured candidate.".to_owned(),
            affected_components: vec!["Xbox Game Bar".to_owned(), "Gaming capture".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["NVIDIA".to_owned(), "AMD".to_owned(), "Intel".to_owned()],
            hardware_requirements: vec!["Game DVR key and value are available".to_owned()],
            documented_purpose: "Control application capture behavior only when the exact Windows feature is present.".to_owned(),
            possible_performance_effect: "No universal FPS benefit has been proven.".to_owned(),
            possible_regressions: vec!["Capture-related features become unavailable".to_owned()],
            rollback_method: "Restore exact value existence, kind and bytes.".to_owned(),
            restart_required: false,
            sources: vec![],
            status: CandidateStatus::Prototype,
        },
        OptimizationKnowledge {
            id: "hpet-timer-firmware".to_owned(),
            title: "HPET/timer compatibility candidate".to_owned(),
            description: "Historical subjective timer configuration experiment; not assumed universal or automatically applicable.".to_owned(),
            affected_components: vec!["Firmware".to_owned(), "Windows timer services".to_owned()],
            supported_windows: vec!["Configuration-specific".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not directly GPU-specific".to_owned()],
            hardware_requirements: vec!["OEM BIOS/UEFI and exact HPET state must be observable".to_owned()],
            documented_purpose: "Investigate platform timer behavior only with individual evidence.".to_owned(),
            possible_performance_effect: "Unknown and cannot be inferred from a prior subjective result.".to_owned(),
            possible_regressions: vec![
                "Compatibility issues".to_owned(),
                "Power or timing regressions".to_owned(),
                "Boot or firmware behavior changes".to_owned(),
            ],
            rollback_method: "Exact firmware or OS state restoration, never assumed or implemented generically.".to_owned(),
            restart_required: true,
            sources: vec![],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "game-mode-policy".to_owned(),
            title: "Windows Game Mode".to_owned(),
            description: "Gaming feature policy that coordinates game scheduling and resource prioritization.".to_owned(),
            affected_components: vec!["Scheduler".to_owned(), "Gaming services".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["NVIDIA".to_owned(), "AMD".to_owned(), "Intel".to_owned()],
            hardware_requirements: vec!["Windows Game Mode setting is exposed and read-only probing succeeds".to_owned()],
            documented_purpose: "Investigate whether the Windows gaming policy improves stability or scheduling for a measured workload.".to_owned(),
            possible_performance_effect: "Potentially workload-dependent; no universal FPS benefit.".to_owned(),
            possible_regressions: vec!["Unexpected scheduling changes".to_owned(), "No measurable improvement".to_owned()],
            rollback_method: "Exact original policy state and per-user setting snapshot.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "Game Mode in Windows".to_owned(),
                organization: "Microsoft Support".to_owned(),
                url: "https://support.microsoft.com/windows/game-mode".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "gpu-hardware-scheduling".to_owned(),
            title: "Hardware-accelerated GPU scheduling".to_owned(),
            description: "GPU scheduling policy that moves scheduling work from CPU to the GPU scheduler/driver stack.".to_owned(),
            affected_components: vec!["GPU scheduler".to_owned(), "Graphics driver".to_owned(), "CPU scheduling".to_owned()],
            supported_windows: vec!["Windows 10 2004+".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["NVIDIA".to_owned(), "AMD".to_owned(), "Intel".to_owned()],
            hardware_requirements: vec!["Supported GPU".to_owned(), "Updated WDDM-compatible driver".to_owned()],
            documented_purpose: "Measure whether HAGS changes frametime latency and GPU scheduling stability.".to_owned(),
            possible_performance_effect: "System and workload dependent; may change frametime stability.".to_owned(),
            possible_regressions: vec!["Driver incompatibility".to_owned(), "Higher CPU/GPU scheduling variance".to_owned()],
            rollback_method: "Registry-backed exact original state and reboot verification.".to_owned(),
            restart_required: true,
            sources: vec![TechnicalSource {
                title: "Hardware-accelerated GPU scheduling".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows/win32/direct3d12/hardware-accelerated-gpu-scheduling".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "eco-qos-process-priority".to_owned(),
            title: "EcoQoS / efficiency-mode class".to_owned(),
            description: "OS process efficiency class that moves suitable background work to efficient cores or lower power states.".to_owned(),
            affected_components: vec!["Process scheduling".to_owned(), "P/E-core scheduler".to_owned(), "Power management".to_owned()],
            supported_windows: vec!["Windows 11".to_owned(), "Supported Windows 10 builds".to_owned()],
            cpu_families: vec!["Intel hybrid".to_owned(), "AMD supported architectures".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Efficiency-aware scheduler".to_owned(), "Measured background process that does not require low latency".to_owned()],
            documented_purpose: "Reduce background resource interference without force-affinity or E-core disabling.".to_owned(),
            possible_performance_effect: "May improve responsiveness and frametime stability in background-heavy workloads.".to_owned(),
            possible_regressions: vec!["Background work becomes slower".to_owned(), "Unexpected latency if a latency-sensitive process is changed".to_owned()],
            rollback_method: "Restore process QoS/efficiency class and verify process state.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "Efficiency mode".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows/apps/performance/efficiency-mode".to_owned(),
            }],
            status: CandidateStatus::Prototype,
        },
        OptimizationKnowledge {
            id: "memory-compression".to_owned(),
            title: "Memory compression".to_owned(),
            description: "Kernel memory compression behavior that reduces paging pressure when RAM is constrained.".to_owned(),
            affected_components: vec!["Memory manager".to_owned(), "CPU".to_owned(), "Storage".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Memory pressure and real measurements".to_owned()],
            documented_purpose: "Investigate memory pressure rather than minimize visible RAM usage.".to_owned(),
            possible_performance_effect: "May reduce hard faults and paging in constrained systems.".to_owned(),
            possible_regressions: vec!["Additional CPU use".to_owned(), "Latency increase in some workloads".to_owned()],
            rollback_method: "No automatic disable; restore exact policy only through a supported reversible mechanism.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "Memory compression".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows/win32/memory/memory-compression".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "pagefile-pressure".to_owned(),
            title: "Pagefile configuration".to_owned(),
            description: "Virtual memory configuration that should be tested against commit pressure and hard faults.".to_owned(),
            affected_components: vec!["Memory manager".to_owned(), "Storage".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Installed storage and measurable commit/hard-fault pressure".to_owned()],
            documented_purpose: "Prevent unnecessary paging by sizing virtual memory from evidence rather than deleting the pagefile.".to_owned(),
            possible_performance_effect: "May reduce severe memory-pressure stalls.".to_owned(),
            possible_regressions: vec!["Crash-dump or application compatibility issues".to_owned(), "Storage wear or capacity pressure".to_owned()],
            rollback_method: "Restore exact pagefile size, location and managed/disabled state.".to_owned(),
            restart_required: true,
            sources: vec![TechnicalSource {
                title: "Virtual memory and page files".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows/win32/memory/page-files".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "storage-write-back-cache".to_owned(),
            title: "Storage write caching policy".to_owned(),
            description: "Device write-caching policy that may affect storage bursts and reliability.".to_owned(),
            affected_components: vec!["Storage controller".to_owned(), "SSD/NVMe cache".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Supported storage class and exact backupable policy".to_owned()],
            documented_purpose: "Investigate storage stalls rather than apply a universal write-cache change.".to_owned(),
            possible_performance_effect: "May affect storage burst latency or throughput.".to_owned(),
            possible_regressions: vec!["Data-loss risk on power loss".to_owned(), "Reduced reliability".to_owned()],
            rollback_method: "Restore exact device policy and verify on reboot.".to_owned(),
            restart_required: true,
            sources: vec![TechnicalSource {
                title: "Storage policy and device settings".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows-server/storage/disk-management/overview-of-disk-management".to_owned(),
            }],
            status: CandidateStatus::Blocked,
        },
        OptimizationKnowledge {
            id: "network-packet-coalescing".to_owned(),
            title: "Network adapter packet-coalescing policy".to_owned(),
            description: "NIC feature that may reduce CPU interrupts or affect latency and throughput.".to_owned(),
            affected_components: vec!["Network adapter".to_owned(), "Interrupt handling".to_owned(), "CPU".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Supported NIC API and measurable network latency/interrupt evidence".to_owned()],
            documented_purpose: "Test whether NIC interrupt or packet behavior improves game latency without universal assumptions.".to_owned(),
            possible_performance_effect: "May reduce interrupts or latency in supported configurations.".to_owned(),
            possible_regressions: vec!["Latency increase".to_owned(), "Throughput loss".to_owned(), "Driver instability".to_owned()],
            rollback_method: "Restore exact adapter advanced-property values.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "Network adapter performance and tuning".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows-server/networking/technologies/network-offload-and-optimization/".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
        OptimizationKnowledge {
            id: "process-priority-foreground".to_owned(),
            title: "Foreground process priority/MMCSS policy".to_owned(),
            description: "Foreground task priority policy, including MMCSS where documented and measurable.".to_owned(),
            affected_components: vec!["Process scheduling".to_owned(), "Multimedia scheduling".to_owned()],
            supported_windows: vec!["Windows 10".to_owned(), "Windows 11".to_owned()],
            cpu_families: vec!["Intel".to_owned(), "AMD".to_owned()],
            gpu_vendors: vec!["Not GPU-specific".to_owned()],
            hardware_requirements: vec!["Measured scheduling contention and exact documented policy support".to_owned()],
            documented_purpose: "Improve foreground scheduling only if repeated measurements prove benefit.".to_owned(),
            possible_performance_effect: "Potentially better frametime stability in scheduling-sensitive workloads.".to_owned(),
            possible_regressions: vec!["Background starvation".to_owned(), "Audio/video or system regressions".to_owned()],
            rollback_method: "Restore exact process priority/MMCSS state and verify system services.".to_owned(),
            restart_required: false,
            sources: vec![TechnicalSource {
                title: "Multimedia Class Scheduler Service".to_owned(),
                organization: "Microsoft Learn".to_owned(),
                url: "https://learn.microsoft.com/windows/win32/procthread/multimedia-class-scheduler-service".to_owned(),
            }],
            status: CandidateStatus::DocumentedNotImplemented,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_entries_require_identifiers_and_safe_status() {
        let entries = built_in_knowledge();
        assert!(entries.len() >= 10);
        assert!(entries.iter().all(|entry| !entry.id.is_empty()));
        assert!(
            entries
                .iter()
                .any(|entry| entry.status == CandidateStatus::DocumentedNotImplemented)
        );
    }

    #[test]
    fn hpet_is_not_implemented_as_a_mutation() {
        let hpet = built_in_knowledge()
            .into_iter()
            .find(|entry| entry.id == "hpet-timer-firmware")
            .expect("HPET knowledge entry should exist");
        assert_ne!(hpet.status, CandidateStatus::Implemented);
        assert_ne!(hpet.status, CandidateStatus::Prototype);
        assert!(hpet.restart_required);
    }
}
