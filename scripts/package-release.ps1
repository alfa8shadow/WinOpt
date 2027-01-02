param(
    [ValidatePattern("^v[0-9]+\.[0-9]+\.[0-9]+$")]
    [string]$Version
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$recorder = Join-Path $root "crates/gui/assets/presentmon/PresentMon-2.6.1-x64.exe"
if ((Get-FileHash -LiteralPath $recorder -Algorithm SHA256).Hash -ne "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a") {
    throw "Unexpected Intel PresentMon image"
}

cargo build --bin WinOpt --release --locked
if ($LASTEXITCODE -ne 0) { throw "Release build failed" }

$releaseDir = Join-Path $root "release"
# The portable build is also the release smoke test. Never ship Cargo's output directory.
$portableDir = Join-Path $releaseDir "portable"
New-Item -ItemType Directory -Path $portableDir -Force | Out-Null
$exe = Join-Path $portableDir "WinOpt.exe"
Copy-Item "target\release\WinOpt.exe" $exe -Force
Push-Location $portableDir
try {
    $json = & $exe --diag --profiles | Out-String
    if ($LASTEXITCODE -ne 0 -or $json.TrimStart() -notmatch '^\[') {
        throw "Embedded diagnostics failed"
    }
    $null = ConvertFrom-Json -InputObject $json
    $device = & $exe --diag --device-check | Out-String
    if ($LASTEXITCODE -ne 0) { throw "Read-only device check failed" }
    $summary = ConvertFrom-Json -InputObject $device
    if ($summary.schema -ne "winopt-device-v1" -or $summary.logical_processors -lt 1 -or $summary.ram_bytes -le 0) {
        throw "Missing or invalid device check measurements"
    }
    $probe = & $exe --diag --presentmon-status | Out-String
    if ($LASTEXITCODE -ne 0) { throw "Embedded recorder probe failed" }
    $status = ConvertFrom-Json -InputObject $probe
    if (-not $status.timed_pid_supported) { throw "Missing recording capabilities. $probe" }
    if (Test-Path -LiteralPath $status.presentmon) { throw "Temporary recorder was not removed" }
} finally {
    Pop-Location
}
Write-Output "Application: $exe"
if (-not $Version) {
    $archive = Join-Path $releaseDir "WinOpt-windows-x64.zip"
    Compress-Archive -LiteralPath $exe -DestinationPath $archive -Force
    Get-FileHash -LiteralPath @($exe, $archive) -Algorithm SHA256 |
        ForEach-Object { "{0}  {1}" -f $_.Hash, (Split-Path -Leaf $_.Path) } |
        Set-Content -LiteralPath (Join-Path $releaseDir "portable-sha256.txt") -Encoding ASCII
    return
}

$packageDir = Join-Path $releaseDir "WinOpt-$Version"
$zipPath = Join-Path $releaseDir "WinOpt-$Version-windows-x64.zip"

New-Item -ItemType Directory -Path $packageDir -Force | Out-Null
Copy-Item $exe $packageDir -Force
Copy-Item "README.md" $packageDir
Copy-Item "LICENSE" $packageDir
Copy-Item "CHANGELOG.md" $packageDir
Copy-Item "docs" $packageDir -Recurse -Force
Copy-Item "ROADMAP.md" $packageDir

if (Test-Path $zipPath) {
    Remove-Item $zipPath -Force
}
# Only package the current payload when reusing an old staging directory.
$payload = foreach ($name in "WinOpt.exe","README.md","LICENSE","CHANGELOG.md","docs","ROADMAP.md") {
    Join-Path $packageDir $name
}
Compress-Archive -LiteralPath $payload -DestinationPath $zipPath

$hashes = @()
foreach ($path in @(
    (Join-Path $packageDir "WinOpt.exe"),
    $zipPath
)) {
    $item = Get-Item $path
    $hash = Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256
    $hashes += "{0}  {1}" -f $hash.Hash, $item.Name
}
$hashes | Set-Content -LiteralPath (Join-Path $releaseDir "SHA256SUMS.txt") -Encoding ASCII

Write-Output "Package: $zipPath"
Write-Output "Checksums: $(Join-Path $releaseDir 'SHA256SUMS.txt')"
