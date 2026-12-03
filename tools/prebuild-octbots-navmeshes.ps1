[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $GameDirectory
)

$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent $PSScriptRoot
$game = (Resolve-Path -LiteralPath $GameDirectory).Path
$vpkDirectory = (Resolve-Path -LiteralPath (Join-Path $game 'vpk')).Path
$builder = (Resolve-Path -LiteralPath (Join-Path $repository 'target/x86_64-pc-windows-gnu/debug/bspeater.exe')).Path
$cache = Join-Path $game 'R2Northstar/octnavs'

if (Get-Process -Name Titanfall2,Titanfall2_trial,NorthstarLauncher -ErrorAction SilentlyContinue) {
    throw 'Close Northstar before building navmeshes.'
}

$localTools = Join-Path $env:LOCALAPPDATA 'bp-ort-tools'
if (Test-Path -LiteralPath (Join-Path $localTools 'tf2-vpkunpack.exe')) {
    $env:Path = "$localTools;$env:Path"
}
Get-Command tf2-vpkunpack -ErrorAction Stop | Out-Null

$tempRoot = (Resolve-Path -LiteralPath $env:TEMP).Path
$scratch = Join-Path $tempRoot ('bp-ort-navmeshes-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $cache | Out-Null
$maps = foreach ($line in Get-Content -LiteralPath (Join-Path $repository 'nix/navmeshes.nix')) {
    if ($line -match '^\s*"(mp_[a-z0-9_]+)"\s*$') { $Matches[1] }
}

foreach ($map in $maps) {
    $destination = Join-Path $cache "$map.navmesh"
    if ((Test-Path -LiteralPath $destination) -and (Get-Item -LiteralPath $destination).Length -gt 0) {
        continue
    }

    if (!(Test-Path -LiteralPath $scratch)) {
        New-Item -ItemType Directory -Path $scratch | Out-Null
    }
    Write-Host "Building $map"
    & $builder --game-dir $vpkDirectory --map-name $map --output $scratch --vpk-dir $scratch --display --no-export-obj
    $output = Join-Path $scratch "$map.navmesh"
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $output) -or (Get-Item -LiteralPath $output).Length -eq 0) {
        throw "Navmesh build failed for $map. The extraction workspace is $scratch"
    }
    Move-Item -LiteralPath $output -Destination $destination -Force
}

if (Test-Path -LiteralPath $scratch) {
    $workspace = Get-Item -LiteralPath $scratch
    if ($workspace.FullName -ne $scratch -or $workspace.Parent.FullName -ne $tempRoot -or
        ($workspace.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected extraction workspace. Finished navmeshes are in $cache"
    }
    Remove-Item -LiteralPath $workspace.FullName -Recurse -Force
}

Write-Host "Navmesh cache ready at $cache"
