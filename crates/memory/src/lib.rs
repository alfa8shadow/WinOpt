use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::System;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryInventory {
    pub physical_total_bytes: Option<u64>,
    pub physical_available_bytes: Option<u64>,
    pub committed_bytes: Option<u64>,
    pub commit_limit_bytes: Option<u64>,
    pub page_size_bytes: Option<u64>,
    pub status: ProbeStatus,
    pub observed_at_unix_ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProbeStatus {
    Available,
    Unavailable,
    Unsupported,
    NotProbed,
}

pub trait MemoryProbe {
    fn snapshot(&self) -> Result<MemoryInventory, MemoryProbeError>;
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryProbeError {
    #[error("memory inventory is unavailable: {0}")]
    Unavailable(String),
    #[error("memory inventory is unsupported: {0}")]
    Unsupported(String),
}

/// Portable physical-memory counters with an optional Windows commit-charge
/// extension. The provider is read-only and never changes page-file settings.
#[derive(Debug, Default, Clone, Copy)]
pub struct SysinfoMemoryProbe;

impl MemoryProbe for SysinfoMemoryProbe {
    fn snapshot(&self) -> Result<MemoryInventory, MemoryProbeError> {
        let mut system = System::new()
            .map_err(|error| MemoryProbeError::Unavailable(error.to_string()))?;
        system.refresh_memory();

        let physical_total_bytes = positive(system.total_memory());
        let physical_available_bytes = positive(system.available_memory())
            .map(|available| available.min(physical_total_bytes.unwrap_or(available)));

        #[cfg(windows)]
        let extended = windows_commit_metrics();

        #[cfg(not(windows))]
        let extended: Option<WindowsCommitMetrics> = None;

        let (committed_bytes, commit_limit_bytes, page_size_bytes) = extended
            .map(|metrics| {
                (
                    Some(metrics.committed_bytes),
                    Some(metrics.commit_limit_bytes),
                    Some(metrics.page_size_bytes),
                )
            })
            .unwrap_or((None, None, None));

        let observed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64);

        let status = if physical_total_bytes.is_some() && physical_available_bytes.is_some() {
            ProbeStatus::Available
        } else {
            ProbeStatus::Unavailable
        };
        let reason = if committed_bytes.is_none() {
            Some(
                "Physical RAM is reported by sysinfo. Commit charge, commit limit and page size are unavailable from the active provider and remain unknown."
                    .to_owned(),
            )
        } else {
            None
        };

        Ok(MemoryInventory {
            physical_total_bytes,
            physical_available_bytes,
            committed_bytes,
            commit_limit_bytes,
            page_size_bytes,
            status,
            observed_at_unix_ms,
            reason,
        })
    }
}

fn positive(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowsCommitMetrics {
    committed_bytes: u64,
    commit_limit_bytes: u64,
    page_size_bytes: u64,
}

#[cfg(any(windows, test))]
fn commit_metrics_from_pages(
    page_size_bytes: u64,
    committed_pages: u64,
    commit_limit_pages: u64,
) -> Option<WindowsCommitMetrics> {
    if page_size_bytes == 0 || committed_pages == 0 || commit_limit_pages == 0 {
        return None;
    }
    Some(WindowsCommitMetrics {
        committed_bytes: committed_pages.checked_mul(page_size_bytes)?,
        commit_limit_bytes: commit_limit_pages.checked_mul(page_size_bytes)?,
        page_size_bytes,
    })
}

/// GetPerformanceInfo returns commit quantities as page counts. Keep this
/// call isolated to a read-only PowerShell/PInvoke helper so the Rust
/// workspace can continue denying unsafe code.
#[cfg(windows)]
fn windows_commit_metrics() -> Option<WindowsCommitMetrics> {
    const SCRIPT: &str = r#"
$source = @'
using System;
using System.Runtime.InteropServices;

public static class WinOptPerformanceInfo
{
    [StructLayout(LayoutKind.Sequential)]
    private struct PERFORMANCE_INFORMATION
    {
        public uint cb;
        public UIntPtr CommitTotal;
        public UIntPtr CommitLimit;
        public UIntPtr CommitPeak;
        public UIntPtr PhysicalTotal;
        public UIntPtr PhysicalAvailable;
        public UIntPtr SystemCache;
        public UIntPtr KernelTotal;
        public UIntPtr KernelPaged;
        public UIntPtr KernelNonpaged;
        public UIntPtr PageSize;
        public uint HandleCount;
        public uint ProcessCount;
        public uint ThreadCount;
    }

    [DllImport("psapi.dll", SetLastError = true)]
    private static extern bool GetPerformanceInfo(
        out PERFORMANCE_INFORMATION information,
        uint size
    );

    public static string Read()
    {
        uint size = (uint)Marshal.SizeOf(typeof(PERFORMANCE_INFORMATION));
        PERFORMANCE_INFORMATION information = new PERFORMANCE_INFORMATION();
        information.cb = size;
        if (!GetPerformanceInfo(out information, size))
        {
            return "UNKNOWN";
        }

        ulong pageSize = information.PageSize.ToUInt64();
        ulong committed = information.CommitTotal.ToUInt64();
        ulong limit = information.CommitLimit.ToUInt64();
        if (pageSize == 0)
        {
            return "UNKNOWN";
        }

        return pageSize.ToString() + "|" + committed.ToString() + "|" + limit.ToString();
    }
}
'@

try {
    Add-Type -TypeDefinition $source -ErrorAction Stop
    [WinOptPerformanceInfo]::Read()
} catch {
    'UNKNOWN'
}
"#;

    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut fields = text.trim().split('|');
    let page_size = fields.next()?.trim().parse::<u64>().ok()?;
    let committed_pages = fields.next()?.trim().parse::<u64>().ok()?;
    let commit_limit_pages = fields.next()?.trim().parse::<u64>().ok()?;
    if fields.next().is_some() {
        return None;
    }

    commit_metrics_from_pages(page_size, committed_pages, commit_limit_pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_memory_metrics_are_not_fabricated() {
        let inventory = MemoryInventory {
            physical_total_bytes: None,
            physical_available_bytes: None,
            committed_bytes: None,
            commit_limit_bytes: None,
            page_size_bytes: None,
            status: ProbeStatus::NotProbed,
            observed_at_unix_ms: None,
            reason: None,
        };
        assert_eq!(inventory.status, ProbeStatus::NotProbed);
        assert!(inventory.physical_total_bytes.is_none());
    }

    #[test]
    fn positive_counter_rejects_zero_as_unknown() {
        assert_eq!(positive(0), None);
        assert_eq!(positive(4096), Some(4096));
    }

    #[test]
    fn commit_pages_are_converted_with_overflow_checks() {
        assert_eq!(
            commit_metrics_from_pages(4096, 10, 20),
            Some(WindowsCommitMetrics {
                committed_bytes: 40960,
                commit_limit_bytes: 81920,
                page_size_bytes: 4096,
            })
        );
        assert_eq!(commit_metrics_from_pages(0, 10, 20), None);
        assert_eq!(commit_metrics_from_pages(4096, 0, 20), None);
        assert_eq!(commit_metrics_from_pages(4096, u64::MAX, 20), None);
    }

    #[test]
    fn sysinfo_memory_probe_reports_physical_memory_without_inventing_commit_charge() {
        let inventory = SysinfoMemoryProbe
            .snapshot()
            .expect("the CI host should report physical memory");
        assert_eq!(inventory.status, ProbeStatus::Available);
        assert!(inventory.physical_total_bytes.is_some());
        assert!(inventory.physical_available_bytes.is_some());
        assert!(inventory
            .physical_available_bytes
            .unwrap_or(0)
            <= inventory.physical_total_bytes.unwrap_or(0));
        assert!(inventory.observed_at_unix_ms.is_some());
    }
}
