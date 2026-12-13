<#
.SYNOPSIS
    Wires SwarmCraft crates (swarm_engine, swarm_ui, swarm_zed_bridge) into a cloned
    upstream/zed fork and runs cargo check to verify compilation.
#>
[CmdletBinding()]
param(
    [switch]$RunBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$zedDir = Join-Path $repoRoot "upstream\zed"
$zedCargo = Join-Path $zedDir "Cargo.toml"

if (-not (Test-Path $zedCargo)) {
    Write-Error "upstream/zed not found. Run scripts/bootstrap-zed-fork.ps1 -InstallToolchain first."
    exit 1
}

$cratesDest = Join-Path $zedDir "crates"
foreach ($crate in @("swarm_engine", "swarm_ui", "swarm_zed_bridge")) {
    $src = Join-Path $repoRoot "crates\$crate"
    $dst = Join-Path $cratesDest $crate
    if (Test-Path $dst) { Remove-Item -Recurse -Force $dst }
    Copy-Item -Recurse -Force $src $dst
    Write-Host "Synced crate: $crate -> $dst" -ForegroundColor Green
}

$cargoContent = Get-Content -Raw $zedCargo
if ($cargoContent -notmatch '"crates/swarm_zed_bridge"') {
    $cargoContent = $cargoContent -replace 'members\s*=\s*\[', "members = [`n    `"crates/swarm_engine`",`n    `"crates/swarm_ui`",`n    `"crates/swarm_zed_bridge`","
    Set-Content -Path $zedCargo -Value $cargoContent -NoNewline
    Write-Host "Registered SwarmCraft crates in upstream/zed/Cargo.toml" -ForegroundColor Cyan
}

if ($RunBuild) {
    Push-Location $zedDir
    try {
        cargo check -p swarm_engine -p swarm_ui -p swarm_zed_bridge
        cargo build --bin zed
    } finally {
        Pop-Location
    }
} else {
    Write-Host "Integration synced. Run with -RunBuild after installing CMake + LLVM/Clang." -ForegroundColor Yellow
}
