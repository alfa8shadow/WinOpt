use serde::Serialize;
use std::{io, net::Ipv4Addr};

#[derive(Debug, Serialize)]
pub struct LinkReport {
    pub target: Ipv4Addr,
    pub sent: usize,
    pub received: usize,
    pub no_reply_percent: f64,
    pub median_ms: Option<u32>,
    pub p95_ms: Option<u32>,
    pub mean_successive_difference_ms: Option<f64>,
    pub samples_ms: Vec<Option<u32>>,
}

fn summarize(target: Ipv4Addr, samples: Vec<Option<u32>>) -> LinkReport {
    let mut values: Vec<_> = samples.iter().flatten().copied().collect();
    values.sort_unstable();
    let n = values.len();
    let percentile = |p: usize| {
        if n == 0 {
            None
        } else {
            Some(values[(p * n).div_ceil(100) - 1])
        }
    };
    let diffs: Vec<_> = samples
        .windows(2)
        .filter_map(|w| Some(f64::from(w[0]?.abs_diff(w[1]?))))
        .collect();
    LinkReport {
        target,
        sent: samples.len(),
        received: n,
        no_reply_percent: 100. * (samples.len() - n) as f64 / samples.len() as f64,
        median_ms: percentile(50),
        p95_ms: percentile(95),
        mean_successive_difference_ms: (!diffs.is_empty())
            .then(|| diffs.iter().sum::<f64>() / diffs.len() as f64),
        samples_ms: samples,
    }
}

/// Explicit, bounded ICMP measurement to one user-selected IPv4 address.
pub fn measure(target: Ipv4Addr, count: usize) -> io::Result<LinkReport> {
    if target.is_multicast()
        || target.is_broadcast()
        || target.is_unspecified()
        || !(5..=60).contains(&count)
    {
        return Err(io::Error::other(
            "expected a unicast IPv4 address and 5..60 probes",
        ));
    }
    let script = r#"
$ErrorActionPreference='Stop'
$p=New-Object System.Net.NetworkInformation.Ping
try {
    for ($i=0;$i -lt [int]$env:WINOPT_COUNT;$i++) {
        $r=$p.Send([ipaddress]$env:WINOPT_IP,900)
        if ($r.Status -eq 'Success') { $r.RoundtripTime } else { 'NA' }
        Start-Sleep -Milliseconds 250
    }
} finally { $p.Dispose() }
"#;
    let root =
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("Windows required"))?;
    let mut cmd = std::process::Command::new(
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("WINOPT_IP", target.to_string())
        .env("WINOPT_COUNT", count.to_string())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("ICMP probe unavailable"));
    }
    let samples = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| match line.trim() {
            "NA" => Ok(None),
            v => v.parse::<u32>().map(Some).map_err(io::Error::other),
        })
        .collect::<io::Result<Vec<_>>>()?;
    if samples.len() != count {
        return Err(io::Error::other("incomplete ping output"));
    }
    Ok(summarize(target, samples))
}
#[test]
fn gaps_are_not_zero_latency_or_jitter_pairs() {
    let result = summarize(
        Ipv4Addr::LOCALHOST,
        vec![Some(4), Some(7), None, Some(90), Some(91)],
    );
    assert_eq!(result.mean_successive_difference_ms, Some(2.));
    assert_eq!(result.p95_ms, Some(91));
    assert_eq!(result.no_reply_percent, 20.);
    assert_eq!(
        summarize(Ipv4Addr::LOCALHOST, vec![None; 5]).median_ms,
        None
    );
}
