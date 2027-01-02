# Read-only unless the CLI explicitly sets WINOPT_APPROVED. Keep process
# handles open for the entire lease so a recycled PID cannot redirect cleanup.
$ErrorActionPreference = 'Stop'
function Get-TrialProcess([int]$Number, [long]$Started, [long]$Created) {
    $process = [Diagnostics.Process]::GetProcessById($Number)
    $null = $process.Handle
    $time = ([DateTimeOffset]$process.StartTime).ToUnixTimeSeconds()
    if ($Created -le 0 -or $process.StartTime.ToFileTimeUtc() -ne $Created -or
        $process.HasExited -or $time -ne $Started -or $process.SessionId -eq 0 -or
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
    $eco = @{}
    $masks = @()
    foreach ($item in $jobs) {
        if ($item.Id -eq $GameProcess.Id -or $ids -contains $item.Id -or $item.HasExited -or
            (Read-TrialPriority $item) -ne $original) { throw 'Expected distinct, running Normal priority jobs' }
        $ids += $item.Id
        if ($env:WINOPT_ECO -eq 'yes') {
            $policy = Read-EcoPolicy $item
            $masks += ('{0}:{1}' -f $policy.ControlMask,$policy.StateMask)
            $speed = Get-SpeedPolicy $policy
            $eco[$item.Id] = [pscustomobject]@{Original=$speed;Expected=$speed;Conflict=$false;Activations=0}
        }
    }
    if ($GameProcess.HasExited -or ($Seconds -ne 0 -and $jobs.Count -ne 1)) { throw 'Invalid session' }
    $snapshot = $masks -join ','
    if ($eco.Count -and ($Seconds -ne 0 -or $env:WINOPT_ADAPTIVE -ne 'yes' -or
        ($Approved -and $env:WINOPT_EXPECT_ECO -cne $snapshot))) {
        throw 'Power policy changed. Preview again.'
    }
    [Console]::WriteLine((@{event='preview';eco_masks=$snapshot; game_pid=$GameProcess.Id; job_pid=$JobProcess.Id;
        job_pids=$ids; job=$JobProcess.ProcessName; original=$original; proposed=$proposed; seconds=$Seconds;
        created=$env:WINOPT_CREATED; pressure=($env:WINOPT_PRESSURE -eq 'yes');
        adaptive=($env:WINOPT_ADAPTIVE -eq 'yes'); approved=$Approved} | ConvertTo-Json -Compress))
    if (-not $Approved) { return }
    if ($Seconds -eq 0) {
        Invoke-FocusSession $GameProcess $jobs $StopSignal $eco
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
function Invoke-FocusSession($GameProcess, $Jobs, $Pipe, $Eco) {
    $expected = @{}
    foreach ($item in $Jobs) { $expected[$item.Id] = 'Normal' }
    $changes = 0
    $paused = $false
    $reason = 'cancelled'
    [Console]::WriteLine('{"event":"trial_started"}')
    try {
        while ($true) {
            if ($GameProcess.HasExited) { $reason='game_exited'; break }
            $adaptive = $env:WINOPT_ADAPTIVE -eq 'yes'
            $request = 'focus?'
            if ($paused) {
                $request = 'idle?'
            } elseif ($adaptive) {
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
            # Always pass through the normal restoration and conflict checks
            # while paused. A wakeup never carries a priority decision.
            if ($paused -and $signal -eq 0) { $paused = $false; continue }
            if ($paused -and $signal -ne 128) { break }
            if ($adaptive -and $signal -eq 128) { $paused = $true; $signal = 0 }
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
                if ($Eco.Count) {
                    Set-EcoState $item $Eco[$item.Id] ($target -eq 'BelowNormal')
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
        $ecoChanges = 0
        $restored = @()
        $exited = @()
        foreach ($item in $Jobs) {
            # Never let a QoS failure suppress the independent priority rollback.
            if ($Eco.Count) {
                try {
                    $ecoChanges += $Eco[$item.Id].Activations
                    if (-not $item.HasExited) { Restore-EcoState $item $Eco[$item.Id] }
                } catch { $failed += $item.Id }
            }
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
        if ($failed.Count -gt 0) { throw ('Check priority or EcoQoS for PID: ' + ($failed -join ', ')) }
        $outcome = if ($restored.Count -eq 0) { 'job_exited' } else { 'restored_verified' }
        [Console]::WriteLine((@{event=$outcome; reason=$reason; activations=$changes;eco_activations=$ecoChanges;
            restored=$restored; exited=$exited} | ConvertTo-Json -Compress))
    }
}
function Get-BackgroundJob($GameProcess, $Number, $Started, $Name, $Created) {
    # Rust checked the owner on the same handle it sampled for the FILETIME.
    $candidate = Get-TrialProcess $Number $Started $Created
    if ($GameProcess.Id -eq $candidate.Id -or [IO.Path]::GetFileName($candidate.MainModule.FileName) -ine $Name) {
        throw 'The selected executable does not match the requested job'
    }
    return $candidate
}
$game = Get-TrialProcess $env:WINOPT_GAME_ID $env:WINOPT_GAME_START $env:WINOPT_GAME_CREATED
$selected = @(Get-BackgroundJob $game $env:WINOPT_JOB_ID $env:WINOPT_JOB_START $env:WINOPT_JOB_NAME $env:WINOPT_JOB_CREATED)
foreach ($extra in (ConvertFrom-Json -InputObject $env:WINOPT_EXTRA_JOBS)) {
    $selected += Get-BackgroundJob $game $extra.pid $extra.started $extra.name $extra.created
}
$inputPipe = [Console]::OpenStandardInput()
$stop = $inputPipe
if ([int]$env:WINOPT_DURATION -ne 0) {
    $stop = $inputPipe.ReadAsync([byte[]]@(0),0,1)
}
Invoke-Trial $game $selected $stop $env:WINOPT_DURATION ($env:WINOPT_APPROVED -eq 'yes')
