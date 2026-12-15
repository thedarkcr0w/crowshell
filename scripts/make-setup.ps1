<#
.SYNOPSIS
Makes a setup of CrowShell to take to another PC: the programs as built, this user's settings,
and what installs them.

.DESCRIPTION
Takes the programs from target\release (build them first: cargo build --release) and, unless
-NoSettings, this user's settings.ini (%LOCALAPPDATA%\CrowShell). What belongs to this PC only
stays here: wallpapers' paths, windows' places, fans, lights, pictures kept, history typed.

The setup is a folder and a .zip of it: Setup.cmd installs for the user who runs it (no
administrator needed) and starts the dock; Uninstall.cmd takes it away again. How CrowShell
starts (beside Explorer, or in its place) is chosen afterwards in CrowShell Settings, Dock.

.EXAMPLE
.\scripts\make-setup.ps1                                  # into target\setup, and a .zip of it
.\scripts\make-setup.ps1 -Zip "$env:USERPROFILE\Desktop\CrowShell-Setup.zip"
.\scripts\make-setup.ps1 -NoSettings                      # CrowShell as it comes
#>
param(
    [string]$Zip,
    [switch]$NoSettings,
    # The setup leaves Task Manager as Windows has it (by default it gives Tasks its place).
    [switch]$NoTaskManager
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$release = Join-Path $repo 'target\release'
$out = Join-Path $repo 'target\setup\CrowShell-Setup'
if (-not $Zip) { $Zip = Join-Path $repo 'target\setup\CrowShell-Setup.zip' }

# The programs install.ps1 installs: the same list.
$install = Join-Path $PSScriptRoot 'install.ps1'
$apps = (Select-String -Path $install -Pattern '^\$apps = (.*)$').Matches[0].Groups[1].Value
$apps = $apps -split ',' | ForEach-Object { $_.Trim().Trim("'") }
# FFmpeg's DLLs for Video, from vendor\ffmpeg: before anything is made.
. (Join-Path $PSScriptRoot 'ffmpeg-dlls.ps1')
$vendor = Find-Ffmpeg $repo
foreach ($a in $apps) {
    if (-not (Test-Path (Join-Path $release "$a.exe"))) {
        throw "$a.exe is not built in $release (cargo build --release)"
    }
}

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
$bin = Join-Path $out 'bin'
New-Item -ItemType Directory -Force -Path $bin | Out-Null
foreach ($a in $apps) { Copy-Item (Join-Path $release "$a.exe") $bin }
Write-FfmpegFolder $vendor (Join-Path $bin 'ffmpeg')
Copy-Item $install $out

$setupArgs = '-From "%~dp0bin"'
if (-not $NoTaskManager) { $setupArgs += ' -TaskManager' }
if (-not $NoSettings) {
    $own = Join-Path $env:LOCALAPPDATA 'CrowShell\settings.ini'
    if (Test-Path $own) {
        $settings = Join-Path $out 'settings'
        New-Item -ItemType Directory -Force -Path $settings | Out-Null
        Copy-Item $own $settings
        $setupArgs += ' -Settings "%~dp0settings"'
        Write-Host "Settings: $own"
    } else {
        Write-Warning "No settings at ${own}: the setup has CrowShell as it comes."
    }
}

# Batch files are written in the console's code page; these are plain ASCII.
@"
@echo off
rem Installs CrowShell for the user who runs this, and starts it.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" $setupArgs
echo.
pause
"@ | Set-Content (Join-Path $out 'Setup.cmd') -Encoding ascii

@"
@echo off
rem Takes CrowShell away again, and gives Windows its own taskbar and desktop back.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Uninstall
echo.
pause
"@ | Set-Content (Join-Path $out 'Uninstall.cmd') -Encoding ascii

@"
CrowShell

To install: unpack this folder anywhere, then double-click Setup.cmd. It installs for the user
who runs it (no administrator needed) into %LOCALAPPDATA%\Programs\CrowShell, adds Start menu
shortcuts, starts the dock, and starts it again at every sign-in.$(if (-not $NoTaskManager) { "
Ctrl+Alt+Del and Ctrl+Shift+Esc open CrowShell's Tasks in place of Task Manager: Windows asks
for an administrator once for that (Shift held while it opens still gives Windows' own)." })$(if (-not $NoSettings) { "

The settings of the PC this was made on come along (settings\settings.ini). Settings that were
on this PC already are kept beside them as settings.ini.before-setup." })

Windows may say it protected the PC, because the programs are not signed: "More info", then
"Run anyway".

Whether CrowShell starts beside Explorer or in its place is chosen in CrowShell Settings, Dock.
To take it away again: Uninstall.cmd.

Video plays films through FFmpeg 9.1, which is licensed under the LGPL v3 and comes unmodified
in bin\ffmpeg (README.txt there says where its source is).
"@ | Set-Content (Join-Path $out 'Read me.txt') -Encoding utf8

if (Test-Path $Zip) { Remove-Item $Zip -Force }
Compress-Archive -Path $out -DestinationPath $Zip
$size = [math]::Round((Get-Item $Zip).Length / 1MB, 1)
Write-Host "Setup: $out"
Write-Host "Zip: $Zip ($size MB)"
