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
    $original = Read-TrialPriority $JobProcess
    if ($original -ne 'Normal') { throw 'Only Normal priority jobs are supported' }
    $proposed = 'BelowNormal'
    [Console]::WriteLine((@{event='preview'; game_pid=$GameProcess.Id; job_pid=$JobProcess.Id;
        job=$JobProcess.ProcessName; original=$original; proposed=$proposed; seconds=$Seconds;
        approved=$Approved} | ConvertTo-Json -Compress))
    if (-not $Approved) { return }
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
$game = Get-TrialProcess $env:WINOPT_GAME_ID $env:WINOPT_GAME_START
$job = Get-TrialProcess $env:WINOPT_JOB_ID $env:WINOPT_JOB_START
if ($game.Id -eq $job.Id -or [IO.Path]::GetFileName($job.MainModule.FileName) -ine $env:WINOPT_JOB_NAME) {
    throw 'The selected executable does not match the requested job'
}
$instance = Get-CimInstance -ClassName Win32_Process -Filter ('ProcessId=' + $job.Id)
$owner = Invoke-CimMethod -InputObject $instance -MethodName GetOwnerSid
if ($owner.ReturnValue -ne 0 -or $owner.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) {
    throw 'The background process must belong to this user'
}
$inputPipe = [Console]::OpenStandardInput()
$stop = $inputPipe.ReadAsync([byte[]]@(0),0,1)
Invoke-Trial $game $job $stop $env:WINOPT_DURATION ($env:WINOPT_APPROVED -eq 'yes')
