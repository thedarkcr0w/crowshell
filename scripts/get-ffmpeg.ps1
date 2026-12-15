<#
.SYNOPSIS
Downloads the FFmpeg that CrowShell Video is built for into vendor\ffmpeg (git-ignored).

.DESCRIPTION
Exactly one file: FFmpeg 9.1 (commit 6a99270c64), BtbN/FFmpeg-Builds' LGPL v3 shared build for
64-bit Windows, from the release tagged autobuild-2026-12-15-12-47. Its SHA-256 is checked
before anything is unpacked; a file that doesn't match is deleted and nothing changes.
vendor\ffmpeg then has bin\ (the DLLs), include\, lib\ and LICENSE.txt. The scripts that
install and package CrowShell take the DLLs from there (scripts\ffmpeg-dlls.ps1);
scripts\ffmpeg-bindings.ps1 reads the headers.

.PARAMETER WhatIf
Says what would be downloaded and where, and does nothing.

.EXAMPLE
.\scripts\get-ffmpeg.ps1 -WhatIf
.\scripts\get-ffmpeg.ps1
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param([switch]$Force)
$ErrorActionPreference = 'Stop'

$tag = 'autobuild-2026-12-15-12-47'
$name = 'ffmpeg-n9.1-36-g6a99270c64-win64-lgpl-shared-9.1'
$url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/$tag/$name.zip"
$sha256 = '4a4ab99b0c347f704b1fbe8da31b162f58c336dfd19e4b1a496f63496cad70a0'

$repo = Split-Path -Parent $PSScriptRoot
$vendor = Join-Path $repo 'vendor'
$dest = Join-Path $vendor 'ffmpeg'

if ((Test-Path (Join-Path $dest 'bin\avcodec-63.dll')) -and -not $Force) {
    Write-Host "FFmpeg is in $dest already (-Force to download it again)."
    return
}
if (-not $PSCmdlet.ShouldProcess($dest, "download $url (SHA-256 $sha256) and unpack it")) {
    return
}

$work = Join-Path ([IO.Path]::GetTempPath()) "crowshell-ffmpeg-$PID"
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
    $zip = Join-Path $work "$name.zip"
    Write-Host "Downloading $url"
    $old = $ProgressPreference
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    } finally {
        $ProgressPreference = $old
    }
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($got -ne $sha256) {
        Remove-Item $zip -Force
        throw "The download is not the file it should be (SHA-256 $got, not $sha256): nothing was unpacked."
    }
    Write-Host "SHA-256 checked: $got"
    $unpacked = Join-Path $work 'unpacked'
    Expand-Archive -Path $zip -DestinationPath $unpacked
    $top = Join-Path $unpacked $name
    if (-not (Test-Path (Join-Path $top 'bin\avcodec-63.dll'))) {
        throw "The archive has no $name\bin\avcodec-63.dll."
    }
    New-Item -ItemType Directory -Force -Path $vendor | Out-Null
    if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
    Move-Item $top $dest
    Write-Host "FFmpeg is in $dest"
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
