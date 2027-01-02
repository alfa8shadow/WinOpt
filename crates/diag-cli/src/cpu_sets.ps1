# Process defaults only. Keep the original handles until verified rollback.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class ProcessSets {
    [DllImport("kernel32.dll", SetLastError=true)]
    public static extern bool GetProcessDefaultCpuSets(IntPtr process, [Out] uint[] ids, uint count, out uint required);
    [DllImport("kernel32.dll", SetLastError=true)]
    public static extern bool SetProcessDefaultCpuSets(IntPtr process, uint[] ids, uint count);
    [DllImport("kernel32.dll", SetLastError=true)]
    public static extern bool IsProcessCritical(IntPtr process, out bool critical);
}
"@
function Read-Sets($App) {
    $buffer = [uint32[]]::new(4096)
    [uint32]$size = 0
    if (-not [ProcessSets]::GetProcessDefaultCpuSets($App.Handle,$buffer,$buffer.Length,[ref]$size)) {
        throw 'Cannot read process CPU Sets'
    }
    if ($size -gt 0) { $buffer[0..($size-1)] | Sort-Object }
}
function Write-Sets($App, [uint32[]]$Ids) {
    $count = $Ids.Length
    if ($count -eq 0) { $Ids = $null }
    if (-not [ProcessSets]::SetProcessDefaultCpuSets($App.Handle,$Ids,$count)) {
        throw 'Cannot set process CPU Sets'
    }
    if ((@(Read-Sets $App) -join ',') -ne ($Ids -join ',')) { throw 'CPU Set readback mismatch' }
}
function Read-Focus($Pipe) {
    [Console]::WriteLine('focus?')
    [Console]::Out.Flush()
    $byte = [byte[]]@(0)
    $read = $Pipe.ReadAsync($byte,0,1)
    if (-not $read.Wait(3000) -or $read.Result -ne 1) { return -1 }
    return [int]$byte[0]
}
function Invoke-Session($Rows,$Pipe) {
    $activations = 0
    try {
        while (-not $Rows[0].App.HasExited) {
            $signal = Read-Focus $Pipe
            if ($signal -notin 0,1 -or $Rows[0].App.HasExited) { break }
            foreach ($entry in $Rows) {
                if ($entry.App.HasExited) { continue }
                $current = @(Read-Sets $entry.App) -join ','
                $expected = $entry.Before
                if ($entry.Changed) { $expected = $entry.After }
                if ($current -ne ($expected -join ',')) {
                    $entry.Changed = $false
                    throw ('External CPU Set change for PID ' + $entry.App.Id)
                }
                if ($signal -eq 1 -and -not $entry.Changed -and $current -ne ($entry.After -join ',')) {
                    $entry.Changed = $true
                    Write-Sets $entry.App $entry.After
                    $activations++
                } elseif ($signal -eq 0 -and $entry.Changed) {
                    Write-Sets $entry.App $entry.Before
                    $entry.Changed = $false
                }
            }
            Start-Sleep -Milliseconds 500
        }
    } finally {
        $failed = @()
        foreach ($entry in $Rows) {
            try {
                if ($entry.App.HasExited) { continue }
                $current = @(Read-Sets $entry.App) -join ','
                if ($current -eq ($entry.Before -join ',')) { continue }
                if (-not $entry.Changed -or $current -ne ($entry.After -join ',')) { throw 'Conflict' }
                Write-Sets $entry.App $entry.Before
            } catch { $failed += $entry.App.Id }
        }
        if ($failed.Count -gt 0) { throw ('Check CPU Sets for PID ' + ($failed -join ', ')) }
    }
    [Console]::WriteLine((@{event='restored'; activations=$activations} | ConvertTo-Json -Compress))
}
function Open-Session($Requests) {
    $rows = @()
    $parts = @()
    foreach ($request in $Requests) {
        $app = [Diagnostics.Process]::GetProcessById($request.pid)
        $null = $app.Handle
        $critical = $true
        if ($app.HasExited -or $app.StartTime.ToFileTimeUtc() -ne [long]$request.created -or
            $app.SessionId -eq 0 -or $app.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId -or
            [IO.Path]::GetFileName($app.MainModule.FileName) -ine $request.name -or
            -not [ProcessSets]::IsProcessCritical($app.Handle,[ref]$critical) -or $critical) {
            throw 'Process unavailable, protected or restarted'
        }
        $before = [uint32[]]@(Read-Sets $app)
        $after = [uint32[]]$request.ids
        if ($after.Length -eq 0) { throw 'Missing CPU Sets' }
        $parts += ('{0}:{1}:{2}:{3}' -f $app.Id,$request.created,($before -join ','),($after -join ','))
        $rows += [pscustomobject]@{App=$app;Before=$before;After=$after;Changed=$false}
    }
    $token = $parts -join ';'
    if (-not $env:WINOPT_SET_REVIEW) {
        [Console]::WriteLine((@{event='preview';review=$token} | ConvertTo-Json -Compress))
        return
    }
    if ($token -cne $env:WINOPT_SET_REVIEW) { throw 'CPU Sets or process changed since review' }
    Invoke-Session $rows ([Console]::OpenStandardInput())
}
Open-Session (ConvertFrom-Json -InputObject $env:WINOPT_SETS)
