param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern("^v[0-9]+\.[0-9]+\.[0-9]+$")]
    [string]$Version
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

cargo build --workspace --release --locked
if ($LASTEXITCODE -ne 0) { throw "Release build failed" }

$releaseDir = Join-Path $root "release"
$packageDir = Join-Path $releaseDir "WinOpt-$Version"
$zipPath = Join-Path $releaseDir "WinOpt-$Version-windows-x64.zip"

New-Item -ItemType Directory -Path $packageDir -Force | Out-Null
Copy-Item "target\release\winopt-gui.exe" $packageDir
Copy-Item "target\release\winopt-diag.exe" $packageDir
Copy-Item "README.md" $packageDir
Copy-Item "LICENSE" $packageDir
Copy-Item "CHANGELOG.md" $packageDir
Copy-Item "docs" $packageDir -Recurse -Force
Copy-Item "ROADMAP.md" $packageDir

if (Test-Path $zipPath) {
    Remove-Item $zipPath -Force
}
Compress-Archive -Path (Join-Path $packageDir "*") -DestinationPath $zipPath

$hashes = @()
foreach ($path in @(
    (Join-Path $packageDir "winopt-gui.exe"),
    (Join-Path $packageDir "winopt-diag.exe"),
    $zipPath
)) {
    $item = Get-Item $path
    $hash = Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256
    $hashes += "{0}  {1}" -f $hash.Hash, $item.Name
}
$hashes | Set-Content -LiteralPath (Join-Path $releaseDir "SHA256SUMS.txt") -Encoding ASCII

Write-Output "Package: $zipPath"
Write-Output "Checksums: $(Join-Path $releaseDir 'SHA256SUMS.txt')"
