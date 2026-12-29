# Windows build of the two executables. No installer, publish, signing or launch.
[CmdletBinding()]
param(
    [string] $ToolsDirectory,
    [string] $ClangCl,
    [switch] $SkipInstall,
    [switch] $UseBuiltFrontend,
    [switch] $Offline
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$settings = @(
    'PATH', 'CARGO_HOME', 'RUSTUP_HOME', 'CARGO_TARGET_DIR', 'CARGO_NET_OFFLINE',
    'CC_x86_64_pc_windows_msvc', 'CXX_x86_64_pc_windows_msvc',
    'PNPM_HOME', 'XDG_CACHE_HOME', 'XDG_CONFIG_HOME', 'DO_NOT_TRACK'
)
$previous = @{}
foreach ($key in $settings) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
}

function Invoke-LanBuildStep {
    param([string] $Program, [string[]] $Arguments)
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with code $LASTEXITCODE" }
}

if ($ToolsDirectory) { $tools = (Resolve-Path -LiteralPath $ToolsDirectory).Path }
if ($ClangCl) { $compiler = (Resolve-Path -LiteralPath $ClangCl).Path }
Push-Location -LiteralPath $root
try {
    $pnpm = 'pnpm.cmd'
    $pnpmArgs = @()
    $store = @()
    if ($ToolsDirectory) {
        $env:CARGO_HOME = Join-Path $tools 'cargo'
        $env:RUSTUP_HOME = Join-Path $tools 'rustup'
        $env:CARGO_TARGET_DIR = Join-Path $tools 'target'
        $rustBin = Join-Path $env:RUSTUP_HOME 'toolchains\stable-x86_64-pc-windows-msvc\bin'
        $env:PATH = "$rustBin;$(Join-Path $tools 'node24');$env:PATH"
        $env:PNPM_HOME = Join-Path $tools 'pnpm-home'
        $env:XDG_CACHE_HOME = Join-Path $tools 'pnpm-cache'
        $env:XDG_CONFIG_HOME = Join-Path $tools 'pnpm-config'
        $pnpm = 'node.exe'
        $pnpmArgs = @( (Join-Path $tools 'pnpm11\bin\pnpm.mjs') )
        $store = @('--store-dir', (Join-Path $tools 'pnpm-store'))
    }
    if ($ClangCl) {
        $env:CC_x86_64_pc_windows_msvc = $compiler
        $env:CXX_x86_64_pc_windows_msvc = $compiler
    }
    $env:DO_NOT_TRACK = '1'
    if ($Offline) { $env:CARGO_NET_OFFLINE = 'true' }

    if (!$UseBuiltFrontend) {
        if (!$SkipInstall) {
            $install = @('install', '--frozen-lockfile', '--ignore-scripts') + $store
            if ($Offline) { $install += '--offline' }
            Invoke-LanBuildStep $pnpm ($pnpmArgs + $install)
        }
        foreach ($task in @('locale:compile', 'check', 'build')) {
            Invoke-LanBuildStep $pnpm ($pnpmArgs + @('run', $task))
        }
    }
    if (!(Test-Path -LiteralPath 'build\index.html' -PathType Leaf)) {
        throw 'Missing compiled frontend in build. Run without -UseBuiltFrontend.'
    }
    $manifest = 'src-tauri\Cargo.toml'
    Invoke-LanBuildStep 'cargo' @(
        'build', '--manifest-path', $manifest, '--locked', '--release', '--workspace',
        '--features', 'gale/custom-protocol'
    )
    $meta = & cargo metadata --format-version 1 --no-deps --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate Cargo output directory' }
    $release = Join-Path ($meta | ConvertFrom-Json).target_directory 'release'
    $out = Join-Path $root 'local\bin'
    [IO.Directory]::CreateDirectory($out) | Out-Null
    Copy-Item -LiteralPath (Join-Path $release 'gale.exe') -Destination (Join-Path $out 'GaleLAN.exe') -Force
    Copy-Item -LiteralPath (Join-Path $release 'gale-lan.exe') -Destination (Join-Path $out 'gale-lan-cli.exe') -Force
    Write-Output "Local executables in $out"
}
finally {
    Pop-Location
    foreach ($key in $settings) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
}
