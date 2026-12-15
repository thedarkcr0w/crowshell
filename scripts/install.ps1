<#
.SYNOPSIS
Installs CrowShell for the current user, or removes it.

.DESCRIPTION
Builds the release, copies the programs to %LOCALAPPDATA%\Programs\CrowShell (with FFmpeg's
DLLs, which Video loads, in its folder "ffmpeg": from vendor\ffmpeg, or the package's
bin\ffmpeg; scripts\get-ffmpeg.ps1 fetches them), adds this
user's sign-in entry (HKCU Run "CrowShell" = crowshell.exe --supervise, the same entry as
the switch in CrowShell Settings), adds Start menu shortcuts, and switches the running dock
to the installed copy. Only the current user's settings are touched: no shell, Winlogon,
policy or default-app changes (AGENTS.md). How CrowShell starts (CrowShell Settings, Dock)
stays as the user chose it; -Uninstall gives Windows' desktop its place back.

A program that is running from the install folder is renamed aside (Windows allows that)
and replaced; the old copy is deleted at the next install.

.EXAMPLE
.\scripts\install.ps1               # build, install, start at sign-in, switch the dock
.\scripts\install.ps1 -NoBuild      # install what is already in target\release
.\install.ps1 -From .\bin -Settings .\settings   # from a setup made by scripts\make-setup.ps1
.\scripts\install.ps1 -Uninstall    # remove the sign-in entry, shortcuts and files
#>
param(
    [switch]$Uninstall,
    [switch]$NoBuild,
    [switch]$NoStart,
    # A folder with the programs already built (a setup for another PC): nothing is built.
    [string]$From,
    # A folder with settings to take (settings.ini): what is there already is kept beside it.
    [string]$Settings,
    # Ctrl+Alt+Del and Ctrl+Shift+Esc open CrowShell's Tasks (for everybody on the PC; Windows
    # asks for an administrator). As the switch in CrowShell Settings, Dock.
    [switch]$TaskManager
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\CrowShell'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$runName = 'CrowShell'
# Where the user may have chosen CrowShell in place of Explorer, and the task that starts it
# (crates/win32/src/signin.rs, ADR-0006).
$winlogon = 'HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Winlogon'
$taskName = 'CrowShell'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'CrowShell'
$apps = 'crowshell', 'crowshell-files', 'crowshell-settings', 'crowshell-tasks', 'crowshell-terminal', 'crowshell-photos', 'crowshell-manage', 'crowshell-gadgets', 'crowshell-notes', 'crowshell-notepad', 'crowshell-write', 'crowshell-calc', 'crowshell-paint', 'crowshell-games', 'crowshell-clock', 'crowshell-recorder', 'crowshell-snip', 'crowshell-print', 'crowshell-agent', 'crowshell-scan', 'crowshell-magnifier', 'crowshell-osk', 'crowshell-charmap', 'crowshell-colors', 'crowshell-player', 'crowshell-video', 'crowshell-saver', 'crowfetch'
$shortcuts = @(
    @{ Name = 'Files'; Exe = 'crowshell-files.exe'; Info = 'CrowShell Files' },
    @{ Name = 'Player'; Exe = 'crowshell-player.exe'; Info = 'CrowShell Player: music and films' },
    @{ Name = 'Video'; Exe = 'crowshell-video.exe'; Info = 'CrowShell Video: films of every kind, through FFmpeg' },
    @{ Name = 'Photos'; Exe = 'crowshell-photos.exe'; Info = 'CrowShell Photos' },
    @{ Name = 'Terminal'; Exe = 'crowshell-terminal.exe'; Info = 'CrowShell Terminal' },
    @{ Name = 'Gadgets'; Exe = 'crowshell-gadgets.exe'; Args = '--gallery'; Info = 'CrowShell Gadgets' },
    @{ Name = 'Sticky Notes'; Exe = 'crowshell-notes.exe'; Info = 'CrowShell Sticky Notes: colored paper to write on' },
    @{ Name = 'Notepad'; Exe = 'crowshell-notepad.exe'; Info = 'CrowShell Notepad' },
    @{ Name = 'Write'; Exe = 'crowshell-write.exe'; Info = 'CrowShell Write: letters and other formatted text (.rtf)' },
    @{ Name = 'Calculator'; Exe = 'crowshell-calc.exe'; Info = 'CrowShell Calculator: standard, scientific, programmer, dates, units' },
    @{ Name = 'Paint'; Exe = 'crowshell-paint.exe'; Info = 'CrowShell Paint' },
    @{ Name = 'Games'; Exe = 'crowshell-games.exe'; Info = 'CrowShell Games: Solitaire, FreeCell, Spider, Minesweeper' },
    @{ Name = 'Clock'; Exe = 'crowshell-clock.exe'; Info = 'CrowShell Clock: stopwatch, timer, alarms' },
    @{ Name = 'Recorder'; Exe = 'crowshell-recorder.exe'; Info = 'CrowShell Recorder: records the microphone' },
    @{ Name = 'Scan'; Exe = 'crowshell-scan.exe'; Info = 'CrowShell Scan: pages into pictures and PDFs' },
    @{ Name = 'Magnifier'; Exe = 'crowshell-magnifier.exe'; Info = 'CrowShell Magnifier: a larger screen, a lens, color filters' },
    @{ Name = 'On-screen keyboard'; Exe = 'crowshell-osk.exe'; Info = 'CrowShell On-screen keyboard: types with the mouse or a finger' },
    @{ Name = 'Character map'; Exe = 'crowshell-charmap.exe'; Info = 'CrowShell Character map: every character of every font' },
    @{ Name = 'Color editor'; Exe = 'crowshell-colors.exe'; Info = 'CrowShell Colors: the colors picked with Win+Shift+C, in every format' },
    @{ Name = 'PC helper'; Exe = 'crowshell-agent.exe'; Info = 'CrowShell PC helper: ask what is wrong with this PC' },
    @{ Name = 'Tasks'; Exe = 'crowshell-tasks.exe'; Info = 'CrowShell Tasks' },
    @{ Name = 'Manage'; Exe = 'crowshell-manage.exe'; Info = 'CrowShell Manage: devices, events, tasks, disks, environment, registry' },
    @{ Name = 'CrowShell Settings'; Exe = 'crowshell-settings.exe'; Info = 'CrowShell Settings' }
)

Add-Type @"
using System; using System.Runtime.InteropServices;
public static class CrowInstall {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@

# Asks the running dock to quit (it restores the stock taskbar) and waits for every dock and
# supervisor process to end. A supervisor stops by itself when the dock quits normally.
function Stop-Dock {
    $h = [CrowInstall]::FindWindowW('CrowShell.Dock', [NullString]::Value)
    if ($h -ne [IntPtr]::Zero) {
        Write-Host 'Closing the running dock...'
        [void][CrowInstall]::PostMessageW($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    for ($i = 0; $i -lt 50; $i++) {
        if (-not (Get-Process crowshell -ErrorAction SilentlyContinue)) { return }
        Start-Sleep -Milliseconds 200
    }
    Write-Warning 'A CrowShell dock process is still running; continuing anyway.'
}

# Replaces (or removes) a file that may be in use: a running .exe is renamed aside first.
function Remove-OrSetAside([string]$path) {
    if (-not (Test-Path $path)) { return }
    try {
        Remove-Item $path -Force
    } catch {
        $aside = "$path.old-$([DateTime]::Now.Ticks)"
        Rename-Item $path (Split-Path $aside -Leaf) -Force
        Write-Host "  $(Split-Path $path -Leaf) is running; the old copy was set aside"
    }
}

function Test-IsShell {
    $v = (Get-ItemProperty -Path $winlogon -Name Shell -ErrorAction SilentlyContinue).Shell
    return "$v" -match 'crowshell\.exe'
}

if ($Uninstall) {
    # Before anything else: without its files, CrowShell as the shell would be an empty screen.
    if (Test-IsShell) {
        $exe = Join-Path $dest 'crowshell.exe'
        if (Test-Path $exe) { & $exe --unshell | Out-Null }
        if (Test-IsShell) { Remove-ItemProperty -Path $winlogon -Name Shell }
        if (Test-IsShell) { throw 'CrowShell is still what Windows starts for you: nothing was removed.' }
        Write-Host 'Windows starts its own desktop again.'
    }
    if (Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue) {
        try {
            Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false
            Write-Host 'Removed the sign-in task.'
        } catch {
            Write-Warning 'The sign-in task "CrowShell" needs an administrator to be removed.'
        }
    }
    # What opens CrowShell in place of Windows' own, while the programs that know how are here.
    $exe = Join-Path $dest 'crowshell.exe'
    if (Test-Path $exe) { Start-Process $exe '--uninstalling' -Wait -WindowStyle Hidden }
    $settings = Join-Path $dest 'crowshell-settings.exe'
    $taskmgr = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe'
    $held = (Get-ItemProperty $taskmgr -Name Debugger -ErrorAction SilentlyContinue).Debugger
    if ("$held" -match 'crowshell-tasks' -and (Test-Path $settings)) {
        try {
            Start-Process $settings '--elevated task-manager off none' -Verb RunAs -Wait
            Write-Host 'Ctrl+Alt+Del opens Windows'' Task Manager again.'
        } catch {
            Write-Warning 'Ctrl+Alt+Del still opens CrowShell''s Tasks (in Program Files): changing that needs an administrator.'
        }
    }
    Remove-ItemProperty -Path $runKey -Name $runName -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $runKey -Name 'CrowShell PC helper' -ErrorAction SilentlyContinue
    Write-Host 'Removed the sign-in entry.'
    Stop-Dock
    if (Test-Path $menu) { Remove-Item $menu -Recurse -Force; Write-Host 'Removed the Start menu shortcuts.' }
    if (Test-Path $dest) {
        Get-ChildItem $dest -File -Recurse | ForEach-Object { Remove-OrSetAside $_.FullName }
        Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
    }
    $d = [CrowInstall]::FindWindowW('CrowShell.Desktop', [NullString]::Value)
    if ($d -ne [IntPtr]::Zero) { [void][CrowInstall]::PostMessageW($d, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); Start-Sleep 2 }
    $g = [CrowInstall]::FindWindowW('CrowShell.Gadgets', [NullString]::Value)
    if ($g -ne [IntPtr]::Zero) { [void][CrowInstall]::PostMessageW($g, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
    $n = [CrowInstall]::FindWindowW('CrowShell.Notes', [NullString]::Value)
    if ($n -ne [IntPtr]::Zero) { [void][CrowInstall]::PostMessageW($n, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
    # By its taskbar: an Explorer that only shows a folder is no desktop.
    if ([CrowInstall]::FindWindowW('Shell_TrayWnd', [NullString]::Value) -eq [IntPtr]::Zero) { Start-Process explorer.exe }
    Write-Host 'CrowShell is uninstalled. The stock taskbar is back.'
    return
}

# Built before the dock is closed: a build that fails leaves everything running.

if ($From) { $NoBuild = $true }
if (-not $NoBuild) {
    Write-Host 'Building the release...'
    Push-Location $repo
    try {
        # cargo reports progress on stderr, which Windows PowerShell would turn into errors.
        $ErrorActionPreference = 'Continue'
        cargo build --release --workspace --exclude crowshell-spike 2>&1 |
            ForEach-Object { "$_" } | Where-Object { $_ -match 'error|warning: unused|Finished' } |
            ForEach-Object { Write-Host "  $_" }
        $built = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($built -ne 0) { throw 'cargo build failed' }
    } finally {
        Pop-Location
    }
}
$release = if ($From) { (Resolve-Path $From).Path } else { Join-Path $repo 'target\release' }
foreach ($a in $apps) {
    if (-not (Test-Path (Join-Path $release "$a.exe"))) { throw "$a.exe is not built in $release" }
}
# FFmpeg's DLLs for Video: the package's folder "ffmpeg", or vendor\ffmpeg of the repository.
$ffmpegFrom = $null
if ($From) {
    $ffmpegFrom = Join-Path $release 'ffmpeg'
    if (-not (Test-Path (Join-Path $ffmpegFrom 'avcodec-63.dll'))) {
        throw "FFmpeg's DLLs are not in ${ffmpegFrom}: this package is not whole."
    }
} else {
    . (Join-Path $PSScriptRoot 'ffmpeg-dlls.ps1')
    $vendor = Find-Ffmpeg $repo
    $ffmpegFrom = Join-Path ([IO.Path]::GetTempPath()) "crowshell-ffmpeg-$PID"
    if (Test-Path $ffmpegFrom) { Remove-Item $ffmpegFrom -Recurse -Force }
    Write-FfmpegFolder $vendor $ffmpegFrom
}

# All of it is there before the dock is closed: where CrowShell is what Windows starts, the
# dock is all the user has, and a full disk must not take it away.
New-Item -ItemType Directory -Force -Path $dest | Out-Null
foreach ($a in $apps) {
    Copy-Item (Join-Path $release "$a.exe") (Join-Path $dest "$a.exe.new") -Force
    # Unpacked from a download, they carry its mark: the user chose to install them.
    if ($From) { Unblock-File (Join-Path $dest "$a.exe.new") -ErrorAction SilentlyContinue }
}
$ffmpegDest = Join-Path $dest 'ffmpeg'
New-Item -ItemType Directory -Force -Path $ffmpegDest | Out-Null
foreach ($f in Get-ChildItem $ffmpegFrom -File) {
    Copy-Item $f.FullName (Join-Path $ffmpegDest "$($f.Name).new") -Force
    if ($From) { Unblock-File (Join-Path $ffmpegDest "$($f.Name).new") -ErrorAction SilentlyContinue }
}
if (-not $From) { Remove-Item $ffmpegFrom -Recurse -Force -ErrorAction SilentlyContinue }

# Settings brought along: taken before the dock starts, so that it starts with them. What was
# there is kept beside them.
if ($Settings) {
    $own = Join-Path $env:LOCALAPPDATA 'CrowShell'
    New-Item -ItemType Directory -Force -Path $own | Out-Null
    foreach ($f in Get-ChildItem $Settings -File) {
        $there = Join-Path $own $f.Name
        if (Test-Path $there) {
            Copy-Item $there "$there.before-setup" -Force
        }
        Copy-Item $f.FullName $there -Force
        Unblock-File $there -ErrorAction SilentlyContinue
        Write-Host "Settings: $($f.Name)"
    }
}

# Started through WMI (Win32_Process.Create), not as a child of this shell: a terminal
# or tool that runs its children in a job object would end the dock when it exits.
function Start-Dock {
    $exe = Join-Path $dest 'crowshell.exe'
    $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
        CommandLine      = "`"$exe`" --supervise"
        CurrentDirectory = $dest
    }
    if ($r.ReturnValue -ne 0) { throw "could not start the dock (Win32_Process.Create $($r.ReturnValue))" }
}

# Whatever goes wrong while the dock is closed: what is installed is started again.
$closed = $false
trap {
    if ($closed -and -not $NoStart) {
        $closed = $false
        $exe = Join-Path $dest 'crowshell.exe'
        if (-not (Test-Path $exe) -and (Test-Path "$exe.new")) { Move-Item "$exe.new" $exe }
        Start-Dock
    }
    break
}

Stop-Dock
$closed = $true

# The desktop (crowshell-files --desktop) outlives a dock that restarts; a new version of it
# has to be started, which the dock does.
$files = Join-Path $dest 'crowshell-files.exe'
if ((Test-Path $files) -and (Get-FileHash $files).Hash -ne (Get-FileHash (Join-Path $release 'crowshell-files.exe')).Hash) {
    $d = [CrowInstall]::FindWindowW('CrowShell.Desktop', [NullString]::Value)
    if ($d -ne [IntPtr]::Zero) { [void][CrowInstall]::PostMessageW($d, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
}
# So do the gadgets.
$gadgets = Join-Path $dest 'crowshell-gadgets.exe'
if ((Test-Path $gadgets) -and (Get-FileHash $gadgets).Hash -ne (Get-FileHash (Join-Path $release 'crowshell-gadgets.exe')).Hash) {
    $g = [CrowInstall]::FindWindowW('CrowShell.Gadgets', [NullString]::Value)
    if ($g -ne [IntPtr]::Zero) { [void][CrowInstall]::PostMessageW($g, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }
}
# And the sticky notes, which save what is on them.
$notes = Join-Path $dest 'crowshell-notes.exe'
if ((Test-Path $notes) -and (Get-FileHash $notes).Hash -ne (Get-FileHash (Join-Path $release 'crowshell-notes.exe')).Hash) {
    Start-Process $notes '--quit' -Wait
}
# Copies set aside by an earlier install, if nothing uses them any more.
Get-ChildItem $dest -Filter '*.old-*' -File -Recurse -ErrorAction SilentlyContinue |
    ForEach-Object { Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue }
Write-Host "Installing to $dest"
foreach ($a in $apps) {
    # What Windows starts at sign-in is never missing for longer than a rename takes.
    $target = Join-Path $dest "$a.exe"
    Remove-OrSetAside $target
    Move-Item "$target.new" $target
}
# FFmpeg's: a DLL that a playing Video holds is set aside as the programs are.
foreach ($new in Get-ChildItem $ffmpegDest -Filter '*.new' -File) {
    $target = $new.FullName.Substring(0, $new.FullName.Length - 4)
    Remove-OrSetAside $target
    Move-Item $new.FullName $target
}
Write-Host "FFmpeg for Video: $ffmpegDest"
# Windows calls a screen saver a .scr: another name of the same file.
$scr = Join-Path $dest 'crowshell-saver.scr'
Remove-OrSetAside $scr
try {
    New-Item -ItemType HardLink -Path $scr -Target (Join-Path $dest 'crowshell-saver.exe') | Out-Null
} catch {
    Copy-Item (Join-Path $dest 'crowshell-saver.exe') $scr
}

$command = "`"$(Join-Path $dest 'crowshell.exe')`" --supervise"
# Never New-Item -Force on an existing key: that empties it (everyone's startup entries).
if (Test-IsShell) {
    Write-Host 'CrowShell starts at sign-in in place of Explorer, as you chose.'
} elseif (Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue) {
    Write-Host 'CrowShell starts at sign-in by its task, as you chose.'
} else {
    if (-not (Test-Path $runKey)) { New-Item -Path $runKey | Out-Null }
    Set-ItemProperty -Path $runKey -Name $runName -Value $command
    Write-Host "Sign-in entry: $command"
}

New-Item -ItemType Directory -Force -Path $menu | Out-Null
$shell = New-Object -ComObject WScript.Shell
foreach ($s in $shortcuts) {
    $lnk = $shell.CreateShortcut((Join-Path $menu "$($s.Name).lnk"))
    $lnk.TargetPath = Join-Path $dest $s.Exe
    $lnk.Arguments = "$($s.Args)"
    $lnk.WorkingDirectory = $dest
    $lnk.Description = $s.Info
    $lnk.Save()
}
Write-Host "Start menu shortcuts: $menu"

# Task Manager's place: Tasks has it where the user gave it (here, or in Settings), and the copy
# that Windows starts is then this version too.
$taskmgr = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe'
$held = (Get-ItemProperty $taskmgr -Name Debugger -ErrorAction SilentlyContinue).Debugger
$copy = Join-Path $env:ProgramFiles 'CrowShell\crowshell-tasks.exe'
$ours = "$held" -match 'crowshell-tasks'
$stale = $ours -and (-not (Test-Path $copy) -or
    (Get-FileHash $copy).Hash -ne (Get-FileHash (Join-Path $dest 'crowshell-tasks.exe')).Hash)
if ($TaskManager -or $stale) {
    try {
        $settingsExe = Join-Path $dest 'crowshell-settings.exe'
        Start-Process $settingsExe '--elevated task-manager on none' -Verb RunAs -Wait
        $held = (Get-ItemProperty $taskmgr -Name Debugger -ErrorAction SilentlyContinue).Debugger
        if ("$held" -match 'crowshell-tasks') {
            Write-Host 'Ctrl+Alt+Del and Ctrl+Shift+Esc open Tasks.'
        } else {
            Write-Warning 'Task Manager stays Windows'' own (another program has its place, or nothing was allowed).'
        }
    } catch {
        Write-Warning 'Task Manager stays Windows'' own: that needs an administrator.'
    }
}

if (-not $NoStart) {
    $closed = $false
    Start-Dock
    Write-Host 'Started the installed dock.'
}
Write-Host 'Done.'
