$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$missing = New-Object 'System.Collections.Generic.List[string]'
function Read-CounterClass([string]$class) {
    try { Get-CimInstance -ClassName $class -OperationTimeoutSec 5 -ErrorAction Stop }
    catch { $missing.Add($class) }
}
$cpu = Read-CounterClass Win32_PerfFormattedData_Counters_ProcessorInformation | Where-Object Name -eq '_Total' | Select-Object -First 1
$memory = Read-CounterClass Win32_PerfFormattedData_PerfOS_Memory | Select-Object -First 1
$processNames = @{}
Get-Process -ErrorAction SilentlyContinue | ForEach-Object { $processNames[$_.Id] = $_.ProcessName }
$gpu = @(Read-CounterClass Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory | ForEach-Object {
    if ($_.Name -match '^pid_(\d+)_(.+)$' -and ($_.DedicatedUsage -gt 0 -or $_.SharedUsage -gt 0)) {
        $processId = [int]$Matches[1]
        [pscustomobject]@{pid=$processId; name=$processNames[$processId]; adapter=$Matches[2]; dedicated_bytes=$_.DedicatedUsage; shared_bytes=$_.SharedUsage}
    }
} | Sort-Object dedicated_bytes -Descending)
$disks = @(Read-CounterClass Win32_PerfFormattedData_PerfDisk_PhysicalDisk | Where-Object Name -ne '_Total' | ForEach-Object {
    [pscustomobject]@{name=$_.Name; queue=$_.CurrentDiskQueueLength; read_bps=$_.DiskReadBytesPersec; write_bps=$_.DiskWriteBytesPersec}
})
$video = @(Read-CounterClass Win32_VideoController | ForEach-Object {
    [pscustomobject]@{name=$_.Name; driver=$_.DriverVersion; refresh_hz=$_.CurrentRefreshRate}
})
[pscustomobject]@{
    captured_utc=[DateTime]::UtcNow.ToString('o')
    dpc_percent=$cpu.PercentDPCTime
    interrupt_percent=$cpu.PercentInterruptTime
    page_reads_per_second=$memory.PageReadsPersec
    pages_input_per_second=$memory.PagesInputPersec
    commit_bytes=$memory.CommittedBytes
    commit_limit_bytes=$memory.CommitLimit
    gpu_processes=$gpu
    disks=$disks
    adapters=$video
    missing=@($missing)
} | ConvertTo-Json -Compress -Depth 5
