#Requires -Version 5.1
<#
.SYNOPSIS
    Starts molcajete-voxl on Windows as an external protocol plugin for molcajete-gateway.

.DESCRIPTION
    Locates molcajete-voxl.exe and optional shared secret files from -SharedSecretFile,
    $env:MOLCAJETE_VOXL_SHARED_SECRET_FILE, <scriptDir>\config\voxl.key (Scoop persist),
    <scriptDir>\voxl.key, or %ProgramData%\molcajete\voxl.key.
#>
[CmdletBinding()]
param(
    [string]$Listen = "127.0.0.1:4832",
    [string]$SharedSecretFile = "",
    [string]$LogLevel = "info"
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$exeCandidates = @(
    (Join-Path $scriptDir "molcajete-voxl.exe"),
    (Join-Path (Get-Location) "molcajete-voxl.exe")
)
$exe = $exeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $exe) {
    $cmd = Get-Command molcajete-voxl.exe -ErrorAction SilentlyContinue
    if ($cmd) { $exe = $cmd.Source }
}
if (-not $exe) {
    throw "molcajete-voxl.exe was not found in the current directory or PATH."
}

$resolvedSecret = $null
if ($SharedSecretFile) {
    $resolvedSecret = $SharedSecretFile
} elseif ($env:MOLCAJETE_VOXL_SHARED_SECRET_FILE) {
    $resolvedSecret = $env:MOLCAJETE_VOXL_SHARED_SECRET_FILE
} elseif (-not $env:MOLCAJETE_VOXL_SHARED_SECRET) {
    $secretCandidates = @(
        (Join-Path $scriptDir "config\voxl.key"),
        (Join-Path $scriptDir "voxl.key")
    )
    if ($env:ProgramData) {
        $secretCandidates += (Join-Path $env:ProgramData "molcajete\voxl.key")
    }
    $resolvedSecret = $secretCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if ($PSBoundParameters.ContainsKey("Listen")) {
    $env:MOLCAJETE_VOXL_LISTEN = $Listen
} elseif (-not $env:MOLCAJETE_VOXL_LISTEN) {
    $env:MOLCAJETE_VOXL_LISTEN = $Listen
}

if ($resolvedSecret) {
    $env:MOLCAJETE_VOXL_SHARED_SECRET_FILE = $resolvedSecret
}

if ($PSBoundParameters.ContainsKey("LogLevel")) {
    $env:MOLCAJETE_VOXL_LOG_LEVEL = $LogLevel
} elseif (-not $env:MOLCAJETE_VOXL_LOG_LEVEL) {
    $env:MOLCAJETE_VOXL_LOG_LEVEL = $LogLevel
}

Write-Host "Starting molcajete-voxl on $($env:MOLCAJETE_VOXL_LISTEN)..."
& $exe
