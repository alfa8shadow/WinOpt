# Read-only unless the CLI explicitly sets WINOPT_APPROVED. Keep process
# handles open for the entire lease so a recycled PID cannot redirect cleanup.
$ErrorActionPreference = 'Stop'
function Get-TrialProcess([int]$Number, [long]$Started) {
    $process = [Diagnostics.Process]::GetProcessById($Number)
    $null = $process.Handle
    $time = ([DateTimeOffset]$process.StartTime).ToUnixTimeSeconds()
    if ($process.HasExited -or $time -ne $Started -or $process.SessionId -eq 0 -or
        $process.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) {
        throw 'Process identity or desktop session changed'
    }
    return $process
}
function Read-TrialPriority($JobProcess) {
    $JobProcess.Refresh()
    return $JobProcess.PriorityClass.ToString()
}
function Invoke-Trial($GameProcess, $JobProcess, $StopSignal, [int]$Seconds, [bool]$Approved) {
    $jobs = @($JobProcess)
    $JobProcess = $jobs[0]
    $original = 'Normal'
    $proposed = 'BelowNormal'
    $ids = @()
    foreach ($item in $jobs) {
        if ($item.Id -eq $GameProcess.Id -or $ids -contains $item.Id -or $item.HasExited -or
            (Read-TrialPriority $item) -ne $original) { throw 'Expected distinct, running Normal priority jobs' }
        $ids += $item.Id
    }
    if ($GameProcess.HasExited -or ($Seconds -ne 0 -and $jobs.Count -ne 1)) { throw 'Invalid session' }
    [Console]::WriteLine((@{event='preview'; game_pid=$GameProcess.Id; job_pid=$JobProcess.Id;
        job_pids=$ids; job=$JobProcess.ProcessName; original=$original; proposed=$proposed; seconds=$Seconds;
        pressure=($env:WINOPT_PRESSURE -eq 'yes');
        adaptive=($env:WINOPT_ADAPTIVE -eq 'yes'); approved=$Approved} | ConvertTo-Json -Compress))
    if (-not $Approved) { return }
    if ($Seconds -eq 0) {
        Invoke-FocusSession $GameProcess $jobs $StopSignal
        return
    }
    if ($StopSignal.IsCompleted -or $GameProcess.HasExited -or $JobProcess.HasExited -or
        (Read-TrialPriority $JobProcess) -ne $original) {
        throw 'Trial cancelled or job changed before apply'
    }
    $reason = 'timeout'
    try {
        $JobProcess.PriorityClass = $proposed
        if ((Read-TrialPriority $JobProcess) -ne $proposed) { throw 'Could not verify priority' }
        [Console]::WriteLine('{"event":"trial_started"}')
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
            if ($StopSignal.IsCompleted) { $reason='cancelled'; break }
            if ($GameProcess.HasExited) { $reason='game_exited'; break }
            if ($JobProcess.HasExited) { $reason='job_exited'; break }
            if ((Read-TrialPriority $JobProcess) -ne $proposed) { $reason='external_change'; break }
            Start-Sleep -Milliseconds 500
        }
    } finally {
        $outcome = 'job_exited'
        if (-not $JobProcess.HasExited) {
            $current = Read-TrialPriority $JobProcess
            if ($current -eq $proposed -and $reason -ne 'external_change') {
                $JobProcess.PriorityClass = $original
                $current = Read-TrialPriority $JobProcess
            }
            if ($current -ne $original) { throw 'Priority conflict or restore failed. Inspect the selected job.' }
            $outcome = 'restored_verified'
        }
        [Console]::WriteLine((@{event=$outcome; reason=$reason} | ConvertTo-Json -Compress))
    }
}
# Only confirmed background processes change. Hold their process handles
# across focus changes and retire the session on any priority conflict.
function Read-FocusSignal($Pipe, $Request) {
    $byte = [byte[]]@(0)
    [Console]::WriteLine($Request)
    [Console]::Out.Flush()
    $read = $Pipe.ReadAsync($byte,0,1)
    if (-not $read.Wait(3000) -or $read.Result -ne 1) { return -1 }
    return [int]$byte[0]
}
function Invoke-FocusSession($GameProcess, $Jobs, $Pipe) {
    $expected = @{}
    foreach ($item in $Jobs) { $expected[$item.Id] = 'Normal' }
    $changes = 0
    $reason = 'cancelled'
    [Console]::WriteLine('{"event":"trial_started"}')
    try {
        while ($true) {
            if ($GameProcess.HasExited) { $reason='game_exited'; break }
            $adaptive = $env:WINOPT_ADAPTIVE -eq 'yes'
            $request = 'focus?'
            if ($adaptive) {
                $GameProcess.Refresh()
                $ticks = @($GameProcess.TotalProcessorTime.Ticks)
                foreach ($sampleProcess in $Jobs) {
                    $sampleProcess.Refresh()
                    if ($sampleProcess.HasExited) { $ticks += 0 }
                    else { $ticks += $sampleProcess.TotalProcessorTime.Ticks }
                }
                $request = 'cpu? ' + ($ticks -join ' ')
            }
            $signal = Read-FocusSignal $Pipe $request
            if ($signal -lt 0 -or $signal -ge (1 -shl $Jobs.Count) -or
                (-not $adaptive -and $signal -gt 1)) { break }
            $index = 0
            $active = 0
            foreach ($item in $Jobs) {
                if ($GameProcess.HasExited) { $reason='game_exited'; break }
                $bit = if ($adaptive) { 1 -shl $index } else { 1 }
                $index++
                $target = if (($signal -band $bit) -ne 0) { 'BelowNormal' } else { 'Normal' }
                if ($item.HasExited) { continue }
                $active++
                if ((Read-TrialPriority $item) -ne $expected[$item.Id]) {
                    $expected.Remove($item.Id)
                    throw ('Priority changed outside WinOpt: PID ' + $item.Id)
                }
                if ($target -ne $expected[$item.Id]) {
                    $item.PriorityClass = $target
                    $expected[$item.Id] = $target
                    if ((Read-TrialPriority $item) -ne $target) { throw 'Priority verification failed' }
                    if ($target -eq 'BelowNormal') { $changes++ }
                }
            }
            if ($GameProcess.HasExited) { $reason='game_exited'; break }
            if ($active -eq 0) { $reason='job_exited'; break }
            Start-Sleep -Milliseconds 500
        }
    } finally {
        # Isolate rollback failures: one conflicting task must never strand another.
        $failed = @()
        $restored = @()
        $exited = @()
        foreach ($item in $Jobs) {
            try {
                if ($item.HasExited) { $exited += $item.Id; continue }
                $current = Read-TrialPriority $item
                if ($expected[$item.Id] -eq 'BelowNormal' -and $current -eq 'BelowNormal') {
                    $item.PriorityClass = 'Normal'
                    $current = Read-TrialPriority $item
                }
                if ($current -ne 'Normal') { throw 'Priority conflict or restore failed' }
                $restored += $item.Id
            } catch {
                $failed += $item.Id
            }
        }
        if ($failed.Count -gt 0) { throw ('Check priority for PID: ' + ($failed -join ', ')) }
        $outcome = if ($restored.Count -eq 0) { 'job_exited' } else { 'restored_verified' }
        [Console]::WriteLine((@{event=$outcome; reason=$reason; activations=$changes;
            restored=$restored; exited=$exited} | ConvertTo-Json -Compress))
    }
}
function Get-BackgroundJob($GameProcess, $Number, $Started, $Name) {
    $candidate = Get-TrialProcess $Number $Started
    if ($GameProcess.Id -eq $candidate.Id -or [IO.Path]::GetFileName($candidate.MainModule.FileName) -ine $Name) {
        throw 'The selected executable does not match the requested job'
    }
    $instance = Get-CimInstance -ClassName Win32_Process -Filter ('ProcessId=' + $candidate.Id)
    $owner = Invoke-CimMethod -InputObject $instance -MethodName GetOwnerSid
    if ($owner.ReturnValue -ne 0 -or $owner.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) {
        throw 'The background process must belong to this user'
    }
    return $candidate
}
$game = Get-TrialProcess $env:WINOPT_GAME_ID $env:WINOPT_GAME_START
$selected = @(Get-BackgroundJob $game $env:WINOPT_JOB_ID $env:WINOPT_JOB_START $env:WINOPT_JOB_NAME)
foreach ($extra in (ConvertFrom-Json -InputObject $env:WINOPT_EXTRA_JOBS)) {
    $selected += Get-BackgroundJob $game $extra.pid $extra.started $extra.name
}
$inputPipe = [Console]::OpenStandardInput()
$stop = $inputPipe
if ([int]$env:WINOPT_DURATION -ne 0) {
    $stop = $inputPipe.ReadAsync([byte[]]@(0),0,1)
}
Invoke-Trial $game $selected $stop $env:WINOPT_DURATION ($env:WINOPT_APPROVED -eq 'yes')
