# ProcessPowerThrottling (4), version 1. Only EXECUTION_SPEED (bit 0)
# belongs to this session. Keep the latest timer-resolution flag intact.
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.ComponentModel;
public static class WinOptEco {
    [StructLayout(LayoutKind.Sequential)]
    public struct Policy {
        public uint Version, ControlMask, StateMask;
    }
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool GetProcessInformation(IntPtr process, int kind, ref Policy data, uint size);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool SetProcessInformation(IntPtr process, int kind, ref Policy data, uint size);
    public static Policy Read(IntPtr process) {
        Policy p = new Policy { Version = 1 };
        if (!GetProcessInformation(process, 4, ref p, 12))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        if (p.Version != 1 || ((p.ControlMask | p.StateMask) & ~5u) != 0)
            throw new InvalidOperationException("Unsupported power policy");
        return p;
    }
    public static void Write(IntPtr process, Policy p) {
        if (!SetProcessInformation(process, 4, ref p, 12))
            throw new Win32Exception(Marshal.GetLastWin32Error());
    }
}
"@
function Read-EcoPolicy($App) {
    return [WinOptEco]::Read($App.Handle)
}
function Write-EcoPolicy($App,$Policy) {
    [WinOptEco]::Write($App.Handle,$Policy)
}
# 0 = scheduler controlled, 1 = explicit high QoS, 3 = explicit EcoQoS.
function Get-SpeedPolicy($Policy) {
    if (($Policy.ControlMask -band 1) -eq 0) { return 0 }
    return 1 + 2 * ($Policy.StateMask -band 1)
}
function Set-EcoState($App,$State,[bool]$Enable) {
    $policy = Read-EcoPolicy $App
    $current = Get-SpeedPolicy $policy
    $target = if ($Enable) { 3 } else { $State.Original }
    if ($current -ne $State.Expected) {
        $State.Conflict = $true
        throw ('External EcoQoS change for PID ' + $App.Id)
    }
    if ($current -eq $target) { return }
    $policy.ControlMask = ($policy.ControlMask -band 4) -bor ($target -band 1)
    $policy.StateMask = ($policy.StateMask -band 4) -bor ($target -shr 1)
    # A write can succeed before a readback failure. Track the attempted
    # assignment so cleanup can still recognize it.
    $State.Expected = $target
    Write-EcoPolicy $App $policy
    if ((Get-SpeedPolicy (Read-EcoPolicy $App)) -ne $target) { throw 'EcoQoS readback failed' }
    if ($Enable) { $State.Activations++ }
}
function Restore-EcoState($App,$State) {
    $current = Get-SpeedPolicy (Read-EcoPolicy $App)
    if ($current -eq $State.Original) { return }
    if ($State.Conflict -or $current -ne $State.Expected) { throw 'EcoQoS conflict' }
    Set-EcoState $App $State $false
}
