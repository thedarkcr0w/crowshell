<#
.SYNOPSIS
Makes the package of a CrowShell release for GitHub: CrowShell-<version>.zip and its
CrowShell-<version>.zip.sha256. Publishes nothing.

.DESCRIPTION
Takes the programs from target\release (build them first: cargo build --release) and packs
them with install.ps1 as make-setup.ps1 does, but never with anybody's settings: CrowShell as
it comes. The version is the workspace's, in Cargo.toml ([workspace.package] version), which is
the one every program says it is (crow_config::CROWSHELL_VERSION).

The ZIP has one folder, CrowShell-<version>, with bin\ (the programs, and FFmpeg's DLLs for Video in bin\ffmpeg, from vendor\ffmpeg: scripts\get-ffmpeg.ps1), install.ps1, Setup.cmd,
Uninstall.cmd, version.txt, LICENSE and Read me.txt. Settings > About downloads it, checks its SHA-256
(GitHub's digest of the asset, else the .sha256 file), and runs install.ps1 -From bin with
nothing else: the settings of the user who updates stay as they are.

At the end it prints the gh command that publishes the release; run it by hand.

.EXAMPLE
cargo build --release; .\scripts\make-release.ps1          # into target\release-package
.\scripts\make-release.ps1 -Out D:\releases
#>
param(
    # Where the programs are (cargo build --release puts them in target\release).
    [string]$Release,
    # Where the package goes.
    [string]$Out
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Release) { $Release = Join-Path $repo 'target\release' }
if (-not $Out) { $Out = Join-Path $repo 'target\release-package' }

# The version: [workspace.package] version = "x.y.z" in Cargo.toml.
$cargo = Get-Content (Join-Path $repo 'Cargo.toml')
$in = $false
$version = $null
foreach ($line in $cargo) {
    if ($line -match '^\s*\[(.+)\]\s*$') { $in = $Matches[1] -eq 'workspace.package'; continue }
    if ($in -and $line -match '^\s*version\s*=\s*"([^"]+)"') { $version = $Matches[1]; break }
}
if (-not $version) { throw 'Cargo.toml has no [workspace.package] version' }
if ($version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') { throw "$version is no version (semver: 1.2.3 or 1.2.3-beta.1)" }

# The programs install.ps1 installs: the same list.
$install = Join-Path $PSScriptRoot 'install.ps1'
$apps = (Select-String -Path $install -Pattern '^\$apps = (.*)$').Matches[0].Groups[1].Value
$apps = $apps -split ',' | ForEach-Object { $_.Trim().Trim("'") }
# FFmpeg's DLLs for Video, from vendor\ffmpeg: before anything is made.
. (Join-Path $PSScriptRoot 'ffmpeg-dlls.ps1')
$vendor = Find-Ffmpeg $repo
foreach ($a in $apps) {
    if (-not (Test-Path (Join-Path $Release "$a.exe"))) {
        throw "$a.exe is not built in $Release (cargo build --release)"
    }
}

$name = "CrowShell-$version"
$stage = Join-Path $Out 'stage'
$folder = Join-Path $stage $name
$zip = Join-Path $Out "$name.zip"
$sum = "$zip.sha256"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
foreach ($f in $zip, $sum) { if (Test-Path $f) { Remove-Item $f -Force } }
$bin = Join-Path $folder 'bin'
New-Item -ItemType Directory -Force -Path $bin | Out-Null
foreach ($a in $apps) { Copy-Item (Join-Path $Release "$a.exe") $bin }
Write-FfmpegFolder $vendor (Join-Path $bin 'ffmpeg')
Copy-Item $install $folder
# The license goes with the programs: CC BY-NC-SA 4.0 asks that it does.
Copy-Item (Join-Path $repo 'LICENSE') $folder
Set-Content (Join-Path $folder 'version.txt') $version -Encoding ascii -NoNewline

# Batch files are written in the console's code page; these are plain ASCII. No -Settings: a
# release has nobody's settings. No -TaskManager: whoever wants Tasks in Task Manager's place
# switches it on in Settings, Dock (and the updater keeps that copy current by install.ps1).
@"
@echo off
rem Installs CrowShell for the user who runs this, and starts it.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -From "%~dp0bin"
echo.
pause
"@ | Set-Content (Join-Path $folder 'Setup.cmd') -Encoding ascii

@"
@echo off
rem Takes CrowShell away again, and gives Windows its own taskbar and desktop back.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Uninstall
echo.
pause
"@ | Set-Content (Join-Path $folder 'Uninstall.cmd') -Encoding ascii

@"
CrowShell $version

To install: unpack this folder anywhere, then double-click Setup.cmd. It installs for the user
who runs it (no administrator needed) into %LOCALAPPDATA%\Programs\CrowShell, adds Start menu
shortcuts, starts the dock, and starts it again at every sign-in.

Windows may say it protected the PC, because the programs are not signed: "More info", then
"Run anyway".

Later versions: CrowShell Settings, About, "Check for updates".
Whether CrowShell starts beside Explorer or in its place is chosen in CrowShell Settings, Dock.
To take it away again: Uninstall.cmd.

CrowShell is licensed under CC BY-NC-SA 4.0 (LICENSE): use it, change it and share it, with
credit, not commercially, and under the same license.

Video plays films through FFmpeg 9.1, which is licensed under the LGPL v3 and comes unmodified
in bin\ffmpeg (README.txt there says where its source is).
"@ | Set-Content (Join-Path $folder 'Read me.txt') -Encoding utf8

# Windows' tar writes ZIPs with forward slashes, which every unpacker reads (Compress-Archive
# of Windows PowerShell 5.1 writes backslashes).
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
& $tar -a -c -f $zip -C $stage $name
if ($LASTEXITCODE -ne 0) { throw "tar could not make $zip ($LASTEXITCODE)" }
Remove-Item $stage -Recurse -Force

$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
# As sha256sum writes it: "<hex>  <name>", with a line end of its own.
[IO.File]::WriteAllText($sum, "$hash  $name.zip`n", [Text.Encoding]::ASCII)

$size = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host "Package: $zip ($size MB)"
Write-Host "SHA-256: $hash"
Write-Host ''
Write-Host 'Nothing was published. To publish this release (GitHub CLI, signed in, from the repository):'
$pre = if ($version -match '-') { ' --prerelease' } else { '' }
Write-Host "  gh release create v$version `"$zip`" `"$sum`" --title `"CrowShell $version`" --notes-file <notes.md>$pre"
Write-Host '(or --generate-notes in place of --notes-file). Settings > About finds releases only'
Write-Host 'while the repository is public.'
