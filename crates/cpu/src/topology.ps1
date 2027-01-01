# One read-only snapshot. Return the native variable-size records via the pipe.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class CpuSets {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetSystemCpuSetInformation(
        [Out] byte[] buffer, uint size, out uint returned, IntPtr process, uint flags);
}
"@
[uint32]$size = 0
$null = [CpuSets]::GetSystemCpuSetInformation($null, 0, [ref]$size, [IntPtr]::Zero, 0)
if ($size -eq 0 -or $size -gt 1MB) { throw 'Invalid CPU Set buffer size' }
$buffer = [byte[]]::new($size)
[uint32]$returned = 0
if (-not [CpuSets]::GetSystemCpuSetInformation($buffer, $size, [ref]$returned, [IntPtr]::Zero, 0)) {
    throw 'CPU Set read failed'
}
[Console]::OpenStandardOutput().Write($buffer, 0, $returned)
