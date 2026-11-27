<#
.SYNOPSIS
  Start (or stop) an Audiobookshelf server whose library is forge-out/library.

.EXAMPLE
  ./scripts/audiobookshelf.ps1          # start
  ./scripts/audiobookshelf.ps1 -Down    # stop
#>
param([switch]$Down)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$compose = Join-Path $PSScriptRoot 'audiobookshelf-compose.yml'

if ($Down) {
    docker compose -f $compose down
    exit $LASTEXITCODE
}

# Bind-mount sources must exist, or Docker creates them root-owned.
$library = Join-Path $root 'forge-out/library'
foreach ($dir in @($library, (Join-Path $root 'forge-out/abs/config'), (Join-Path $root 'forge-out/abs/metadata'))) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}

docker compose -f $compose up -d
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Show the address a phone on the same network (e.g. your hotspot) should use.
$ips = Get-NetIPAddress -AddressFamily IPv4 |
    Where-Object { $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' } |
    Select-Object -ExpandProperty IPAddress
Write-Host ''
Write-Host 'Audiobookshelf is running.'
Write-Host '  On this PC:  http://localhost:13378'
foreach ($ip in $ips) { Write-Host "  From phone:  http://${ip}:13378" }
Write-Host ''
Write-Host 'First run: create the admin user, then add a library pointing at /audiobooks.'
Write-Host 'Then run: cargo xtask --library-dir forge-out/library --abs-url http://localhost:13378 --abs-library-id <id> --abs-token <admin API key>'
Write-Host 'If the phone cannot connect, allow TCP 13378 through Windows Firewall'
Write-Host '(and set the hotspot network profile to Private).'
