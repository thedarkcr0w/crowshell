# What of FFmpeg goes with CrowShell, beside the programs in a folder "ffmpeg": the six DLLs
# Video loads when it opens a film (crates\render\src\ffmpeg\dll.rs), FFmpeg's license, and a
# word on where it comes from. Dot-sourced by install.ps1, make-setup.ps1 and make-release.ps1.

$FfmpegDlls = @('avcodec-63.dll', 'avformat-63.dll', 'avutil-61.dll', 'avfilter-12.dll', 'swresample-7.dll', 'swscale-10.dll')

$FfmpegReadme = @"
FFmpeg

CrowShell Video plays films through FFmpeg 9.1 (commit 6a99270c64), built by BtbN/FFmpeg-Builds
as its "win64-lgpl-shared" build (ffmpeg-n9.1-36-g6a99270c64-win64-lgpl-shared-9.1.zip), and
used unmodified: avcodec-63, avformat-63, avutil-61, avfilter-12, swresample-7 and swscale-10.

FFmpeg is licensed under the GNU Lesser General Public License, version 3 (LICENSE.txt). These
DLLs are loaded by CrowShell Video at run time and can be replaced by other builds of the same
version.

The source:
  https://github.com/FFmpeg/FFmpeg/tree/6a99270c64
  https://github.com/BtbN/FFmpeg-Builds
"@

# vendor\ffmpeg of this checkout, or of the main checkout of a worktree.
function Find-Ffmpeg([string]$repo) {
    $places = @(Join-Path $repo 'vendor\ffmpeg')
    $common = (git -C $repo rev-parse --path-format=absolute --git-common-dir 2>$null)
    if ($common) { $places += Join-Path (Split-Path -Parent $common) 'vendor\ffmpeg' }
    foreach ($p in $places) {
        $all = $FfmpegDlls | ForEach-Object { Test-Path (Join-Path $p "bin\$_") }
        if ($all -notcontains $false) { return $p }
    }
    throw "FFmpeg's DLLs are not in $(Join-Path $repo 'vendor\ffmpeg\bin'): run scripts\get-ffmpeg.ps1"
}

# The folder "ffmpeg" of a package or an install, made in $to from vendor\ffmpeg.
function Write-FfmpegFolder([string]$vendor, [string]$to) {
    New-Item -ItemType Directory -Force -Path $to | Out-Null
    foreach ($d in $FfmpegDlls) { Copy-Item (Join-Path $vendor "bin\$d") $to -Force }
    Copy-Item (Join-Path $vendor 'LICENSE.txt') $to -Force
    Set-Content (Join-Path $to 'README.txt') $FfmpegReadme -Encoding utf8
}
