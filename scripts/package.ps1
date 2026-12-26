# Build and package only named, public inputs. Do not copy a data directory.
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$Destination
)
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
if (-not $SkipBuild) {
    Push-Location -LiteralPath $project
    try {
        cargo build --release --locked --offline
        if ($LASTEXITCODE -ne 0) { throw "Release build failed" }
    } finally { Pop-Location }
}
$binary = Join-Path $project 'target\release\dayloop.exe'
$hash = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash
if (-not $Destination) { $Destination = Join-Path $project 'target\distribution' }
$stem = 'dayloop-windows-' + $hash.Substring(0,12).ToLowerInvariant()
$folder = Join-Path $Destination $stem
$zip = "$folder.zip"
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $zip)) {
    throw "Output already exists. Choose a new -Destination to keep existing files."
}
New-Item -ItemType Directory -Path $folder | Out-Null
Copy-Item -LiteralPath $binary -Destination (Join-Path $folder 'dayloop.exe')
Copy-Item -LiteralPath (Join-Path $project 'docs\start-windows.txt') -Destination (Join-Path $folder 'START.txt')
[IO.File]::WriteAllText((Join-Path $folder 'Demo.cmd'), "@echo off`r`n`"%~dp0dayloop.exe`" demo`r`n", [Text.Encoding]::ASCII)
[IO.File]::WriteAllText((Join-Path $folder 'Reminders.cmd'), "@echo off`r`n`"%~dp0dayloop.exe`" remind --watch`r`n", [Text.Encoding]::ASCII)
[IO.File]::WriteAllText((Join-Path $folder 'SHA256.txt'), "$hash  dayloop.exe`r`n", [Text.Encoding]::ASCII)
Compress-Archive -LiteralPath $folder -DestinationPath $zip
Get-FileHash -LiteralPath $zip -Algorithm SHA256
