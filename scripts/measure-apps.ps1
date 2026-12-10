<#
.SYNOPSIS
What the apps cost: memory, threads, handles and processor time, at the first frame, after
being used, minimized, and after being used many times over (which must add nothing).

.DESCRIPTION
Every app runs hidden (CROWSHELL_TEST_MONITOR=hidden: its window is made and never shown, and
a posted WM_PAINT draws a frame), with a %LOCALAPPDATA% of its own, so nothing of the user's
changes and nobody is disturbed. What a user would do is posted to its window. The files it
needs (10,000 in a folder, 50 photos, a long text) are made once, in -Data.

Columns: First = ms from the process's start to its first frame. MB = private bytes, WS = the
private working set (what Task Manager shows), Shared = the window's picture, shared with GDI. Min = minimized. Idle = processor
time in ms per second while nothing happens, after use and minimized. Frame = ms to draw one,
the median while scrolling.

.EXAMPLE
.\scripts\measure-apps.ps1                             # everything in target\release
.\scripts\measure-apps.ps1 -Apps settings,files -Runs 3
.\scripts\measure-apps.ps1 -Bin C:\old -Csv old.csv    # another build, into a file
#>
param(
    [string]$Bin = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release'),
    [string[]]$Apps,
    [int]$Runs = 1,
    [string]$Data = (Join-Path $env:TEMP 'crowshell-measure'),
    [int]$Long = 0,          # so many times more of the same use, to look for leaks
    [string]$Csv,
    [switch]$Quick,          # only the first frame
    [switch]$Pages           # Settings: every page on a line of its own
)
$ErrorActionPreference = 'Stop'
Add-Type -Path (Join-Path $PSScriptRoot 'measure-apps.cs') -ReferencedAssemblies System, System.Core

$sections = 65
$Data = (New-Item -ItemType Directory -Force $Data).FullName
$local = (New-Item -ItemType Directory -Force (Join-Path $Data 'local')).FullName

# --- What there is to look at ---------------------------------------------------------------

function Get-Folder {
    $dir = Join-Path $Data 'ten thousand'
    if (-not (Test-Path $dir)) {
        New-Item -ItemType Directory $dir | Out-Null
        $kinds = 'txt', 'docx', 'pdf', 'mp3', 'rs', 'zip', 'png', 'json', 'xlsx', 'log'
        for ($i = 0; $i -lt 10000; $i++) {
            [IO.File]::WriteAllText("$dir\Some file with a name $i.$($kinds[$i % 10])", "x")
        }
    }
    $dir
}

function Get-Photos {
    $dir = Join-Path $Data 'photos'
    if (-not (Test-Path $dir)) {
        New-Item -ItemType Directory $dir | Out-Null
        Add-Type -AssemblyName System.Drawing
        for ($i = 0; $i -lt 50; $i++) {
            $b = New-Object Drawing.Bitmap 4000, 3000
            $g = [Drawing.Graphics]::FromImage($b)
            $at = New-Object Drawing.Rectangle 0, 0, 4000, 3000
            $c1 = [Drawing.Color]::FromArgb(255, ($i * 37) % 256, ($i * 91) % 256, 200)
            $brush = New-Object Drawing.Drawing2D.LinearGradientBrush $at, $c1, ([Drawing.Color]::Black), 45.0
            $g.FillRectangle($brush, $at)
            for ($k = 0; $k -lt 60; $k++) { $g.DrawEllipse([Drawing.Pens]::White, $k * 50, $k * 30, 900, 700) }
            $g.Dispose()
            $b.Save("$dir\Photo $($i + 100).jpg", [Drawing.Imaging.ImageFormat]::Jpeg)
            $b.Dispose()
        }
    }
    $dir
}

function Get-Text([int]$mb) {
    $file = Join-Path $Data "text $mb.txt"
    if (-not (Test-Path $file)) {
        $w = New-Object IO.StreamWriter $file
        $line = 'The quick brown fox jumps over the lazy dog, again and again and again: '
        $left = $mb * 1MB
        for ($i = 0; $left -gt 0; $i++) { $l = "$line$i"; $w.WriteLine($l); $left -= $l.Length + 2 }
        $w.Close()
    }
    $file
}

function Get-Lines {
    $file = Join-Path $Data 'lines.txt'
    if (-not (Test-Path $file)) {
        1..10000 | ForEach-Object { "$([char]27)[3$($_ % 8)mline $_$([char]27)[0m of some text that a program wrote, as programs do, until the window's end" } |
            Set-Content -Encoding ascii $file
    }
    $file
}

function Get-Document {
    $file = Join-Path $Data 'letter.rtf'
    if (-not (Test-Path $file)) {
        $p = 1..400 | ForEach-Object { "\b Part $_\b0\par The quick brown fox jumps over the lazy dog, and \i again\i0  and again and again, until the line is full and there is another.\par" }
        Set-Content -Encoding ascii $file "{\rtf1\ansi{\fonttbl{\f0 Segoe UI;}}\f0\fs22 $($p -join "`r`n")}"
    }
    $file
}

# --- The apps, and how each is used ---------------------------------------------------------

function Show-Section($r, [int]$i) { $r.PostNamed('CrowShell.Settings.ShowSection', $i, 0) }

$script:pageTimes = @{}
$all = [ordered]@{
    settings  = @{ Use = {
            param($r, $round)
            for ($i = 0; $i -lt $sections; $i++) {
                Show-Section $r $i
                $ms = $r.Frame()
                if ($round -eq 0) { Start-Sleep -Milliseconds 350; [void]$r.Frame() }
                $r.Scroll(700, 400, -1, 3)
                $script:pageTimes["$i"] = @($script:pageTimes["$i"]) + $ms
            }
            Show-Section $r 0
            [void]$r.Frame()
        }; Again = 4
    }
    files     = @{ Args = { '"' + (Get-Folder) + '"' }; Use = {
            param($r, $round)
            # Ctrl and the wheel go through the views.
            for ($v = 0; $v -lt 7; $v++) {
                $r.Scroll(700, 400, -1, 60)
                $r.Scroll(700, 400, -40, 10)
                $r.Hold(@(0x11, 0xA2), $true)
                $r.Wheel(700, 400, $(if ($round % 2) { 1 } else { -1 }))
                [void]$r.Settle(5000)
                $r.Hold(@(0x11, 0xA2), $false)
                [void]$r.Frame()
                $r.Scroll(700, 400, 100, 8)
            }
        }; Again = 3
    }
    tasks     = @{ Use = {
            param($r, $round)
            for ($i = 0; $i -lt 8; $i++) {
                $r.Click(28, 48 + 46 + $i * 40 + 18)
                for ($k = 0; $k -lt 5; $k++) { Start-Sleep -Milliseconds 600; [void]$r.Frame() }
                $r.Scroll(700, 400, -1, 20)
                $r.Scroll(700, 400, 10, 2)
            }
            $r.Click(28, 48 + 46 + 18)
            [void]$r.Frame()
        }; Again = 2
    }
    manage    = @{ Use = {
            param($r, $round)
            for ($i = 0; $i -lt 6; $i++) {
                $r.Click(80, 52 + $i * 38 + 17)
                [void]$r.Frame()
                Start-Sleep -Milliseconds $(if ($round) { 300 } else { 2500 })
                [void]$r.Frame()
                $r.Scroll(600, 500, -1, 10)
            }
            $r.Click(80, 52 + 17)
            [void]$r.Frame()
        }; Again = 4
    }
    terminal  = @{ Args = { 'cmd /k type "' + (Get-Lines) + '"' }; Wait = 3; Use = {
            param($r, $round)
            if ($round) { foreach ($c in ("type `"$(Get-Lines)`"" + "`r").ToCharArray()) { $r.Char($c) }; Start-Sleep 2; [void]$r.Frame() }
            $r.Scroll(500, 300, 3, 80)
            $r.Scroll(500, 300, -3, 90)
        }; Again = 3
    }
    photos    = @{ Args = { '"' + (Join-Path (Get-Photos) 'Photo 100.jpg') + '"' }; Wait = 2; Use = {
            param($r, $round)
            for ($i = 0; $i -lt 50; $i++) { $r.Key(0x27); for ($k = 0; $k -lt 4; $k++) { [void]$r.Frame(500); Start-Sleep -Milliseconds 40 } }
        }; Again = 2
    }
    player    = @{ Wait = 3; Use = {
            param($r, $round)
            for ($y = 60; $y -lt 420; $y += 40) { $r.Click(90, $y); [void]$r.Frame(); Start-Sleep -Milliseconds 300; $r.Scroll(700, 400, -1, 15) }
        }; Again = 3
    }
    notepad   = @{ Args = { '"' + (Get-Text 200) + '"' }; Wait = 4; Use = {
            param($r, $round)
            $r.Scroll(500, 400, -3, 60)
            foreach ($c in 'Some words that are typed here'.ToCharArray()) { $r.Char($c); [void]$r.Frame(1000) }
            $r.Scroll(500, 400, 3, 60)
        }; Again = 3
    }
    write     = @{ Args = { '"' + (Get-Document) + '"' }; Wait = 1; Use = {
            param($r, $round)
            $r.Scroll(500, 400, -3, 60)
            foreach ($c in 'Some words that are typed here'.ToCharArray()) { $r.Char($c); [void]$r.Frame(1000) }
            $r.Scroll(500, 400, 3, 60)
        }; Again = 3
    }
    paint     = @{ Use = {
            param($r, $round)
            for ($i = 0; $i -lt 30; $i++) {
                $r.Post(0x0201, 1, ((300 + $i) -shl 16) -bor 400)
                for ($k = 0; $k -lt 10; $k++) { $r.Post(0x0200, 1, ((300 + $i + $k * 8) -shl 16) -bor (400 + $k * 10)); [void]$r.Frame(500) }
                $r.Post(0x0202, 0, ((400 + $i) -shl 16) -bor 500)
                [void]$r.Frame(500)
            }
        }; Again = 2
    }
    calc      = @{ Use = {
            param($r, $round)
            for ($i = 0; $i -lt 20; $i++) { foreach ($c in "12.5*3+$i`r".ToCharArray()) { $r.Char($c); [void]$r.Frame(500) }; $r.Key(0x0D) }
            $r.Scroll(300, 300, -1, 20)
        }; Again = 3
    }
    games     = @{ Use = { param($r, $round) for ($i = 0; $i -lt 60; $i++) { $r.Post(0x0200, 0, (300 -shl 16) -bor (200 + 8 * $i)); [void]$r.Frame(500) } }; Again = 2 }
    clock     = @{ Use = { param($r, $round) for ($i = 0; $i -lt 60; $i++) { [void]$r.Frame(500) } }; Again = 2 }
    recorder  = @{ Use = { param($r, $round) $r.Scroll(300, 300, -1, 60) }; Again = 2 }
    scan      = @{ Use = { param($r, $round) $r.Scroll(300, 300, -1, 60) }; Again = 2 }
    charmap   = @{ Use = { param($r, $round) $r.Scroll(500, 400, -3, 100); $r.Scroll(500, 400, 3, 100) }; Again = 2 }
    colors    = @{ Use = { param($r, $round) for ($i = 0; $i -lt 60; $i++) { $r.Post(0x0200, 0, (200 -shl 16) -bor (100 + 5 * $i)); [void]$r.Frame(500) } }; Again = 2 }
    magnifier = @{ Use = { param($r, $round) for ($i = 0; $i -lt 30; $i++) { [void]$r.Frame(500) } }; Again = 2 }
    osk       = @{ Use = { param($r, $round) for ($i = 0; $i -lt 30; $i++) { [void]$r.Frame(500) } }; Again = 2 }
    agent     = @{ Use = { param($r, $round) $r.Scroll(500, 400, -1, 30) }; Again = 2 }
}

# --- Measuring ------------------------------------------------------------------------------

function Get-Median($v) { $s = @($v | Where-Object { $_ -ne $null } | Sort-Object); if ($s.Count) { $s[[int][Math]::Floor(($s.Count - 1) / 2)] } }

function Measure-App([string]$name, $app) {
    $exe = Join-Path $Bin "crowshell-$name.exe"
    if (-not (Test-Path $exe)) { return }
    $arguments = if ($app.Args) { & $app.Args } else { '' }
    $r = New-Object CrowMeasure.Run $exe, $arguments, $local, $null
    try {
        if (-not $r.Find(5000)) { Write-Warning "${name}: no window. $($r.Said -join ' | ')"; return }
        [void]$r.Frame()
        Start-Sleep -Milliseconds 2500
        $a = $r.Cost()
        $o = [ordered]@{ App = $name; First = [Math]::Round($r.FirstFrameMs, 0); MB = $a.Private; WS = $a.PrivateWs; Threads = $a.Threads; Handles = $a.Handles; Dlls = $a.Dlls; Shared = $a.Shared }
        if (-not $Quick) {
            if ($app.Wait) { Start-Sleep $app.Wait; [void]$r.Frame() }
            if (-not $r.Settle(5000)) { Write-Warning "${name}: stuck" }
            & $app.Use $r 0
            $drawn = $r.Drawn.ToArray()
            Start-Sleep -Milliseconds 1500
            $b = $r.Cost()
            $cpu = $r.Cpu(); Start-Sleep 4; $idle = ($r.Cpu() - $cpu) / 4
            for ($k = 1; $k -le $app.Again + $Long; $k++) { & $app.Use $r $k }
            Start-Sleep -Milliseconds 1500
            $c = $r.Cost()
            $r.Minimize()
            [void]$r.Settle(5000)
            Start-Sleep -Milliseconds 2500
            $d = $r.Cost()
            $cpu = $r.Cpu(); Start-Sleep 4; $idleMin = ($r.Cpu() - $cpu) / 4
            $r.Restore()
            $back = $r.Frame()
            $o.UsedMB = $b.Private; $o.UsedWS = $b.PrivateWs
            $o.AgainMB = $c.Private; $o.AgainWS = $c.PrivateWs
            $o.MinMB = $d.Private; $o.MinWS = $d.PrivateWs
            $o.Idle = $idle; $o.IdleMin = $idleMin
            $o.Frame = Get-Median $drawn
            $o.Worst = ($drawn | Select-Object -Skip 1 | Measure-Object -Maximum).Maximum
            $o.Back = $back
            $o.Thr = $c.Threads; $o.Hnd = $c.Handles; $o.Gdi = $c.Gdi; $o.Usr = $c.User
            $o.MinThr = $d.Threads
        }
        if ($r.Seen) { Write-Warning "${name}: its window was seen" }
        if ($r.P.HasExited) { Write-Warning "${name}: ended. $($r.Said -join ' | ')" }
        [pscustomobject]$o
    } finally { $r.Dispose() }
}

$names = if ($Apps) { $Apps } else { $all.Keys }
$rows = foreach ($n in $names) {
    $v = @(for ($k = 0; $k -lt $Runs; $k++) { Measure-App $n $all[$n] })
    if (-not $v.Count) { continue }
    $o = [ordered]@{ App = $n }
    foreach ($p in $v[0].PSObject.Properties | Where-Object Name -ne 'App') {
        $o[$p.Name] = [Math]::Round([double](Get-Median ($v | ForEach-Object { $_.($p.Name) })), 1)
    }
    [pscustomobject]$o
}
if ($Csv) { $rows | Export-Csv -NoTypeInformation -Encoding utf8 $Csv }
$rows | Sort-Object { if ($_.AgainMB) { $_.AgainMB } else { $_.MB } } -Descending | Format-Table * -AutoSize | Out-String -Width 300
if ($Pages) {
    0..($sections - 1) | ForEach-Object {
        $t = @($script:pageTimes["$_"]) | Where-Object { $_ }
        [pscustomobject]@{ Page = $_; First = [Math]::Round($t[0], 1); Median = [Math]::Round((Get-Median $t), 1) }
    } | Sort-Object First -Descending | Format-Table -AutoSize
}
