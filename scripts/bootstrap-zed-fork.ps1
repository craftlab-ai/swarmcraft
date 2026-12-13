<#
.SYNOPSIS
    Bootstraps Windows native prerequisites (CMake, LLVM/Clang) and shallow-clones
    zed-industries/zed into upstream/zed for SwarmCraft's GPUI + IDE integration.
#>
[CmdletBinding()]
param(
    [switch]$InstallToolchain,
    [string]$ZedBranch = "main"
)

$ErrorActionPreference = "Stop"

Write-Host "== SwarmCraft Zed Fork Bootstrap ==" -ForegroundColor Cyan

$missing = @()
foreach ($tool in @("cmake", "clang", "cargo", "git")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        $missing += $tool
    }
}

if ($missing.Count -gt 0) {
    Write-Host "Missing tools: $($missing -join ', ')" -ForegroundColor Yellow
    if ($InstallToolchain) {
        if ($missing -contains "cmake") {
            winget install --id Kitware.CMake -e --accept-source-agreements --accept-package-agreements
        }
        if ($missing -contains "clang") {
            winget install --id LLVM.LLVM -e --accept-source-agreements --accept-package-agreements
        }
        Write-Host "Toolchain installation finished. Restart your shell to refresh PATH." -ForegroundColor Green
    } else {
        Write-Host "Run with -InstallToolchain to install missing CMake/LLVM via winget." -ForegroundColor Yellow
    }
} else {
    Write-Host "All native prerequisites detected (cmake, clang, cargo, git)." -ForegroundColor Green
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$zedDir = Join-Path $repoRoot "upstream\zed"

if (-not (Test-Path $zedDir)) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $zedDir) | Out-Null
    Write-Host "Cloning zed-industries/zed (shallow, branch: $ZedBranch)..." -ForegroundColor Cyan
    git clone --depth 1 --branch $ZedBranch https://github.com/zed-industries/zed.git $zedDir
} else {
    Write-Host "upstream/zed already exists at $zedDir" -ForegroundColor Green
}
