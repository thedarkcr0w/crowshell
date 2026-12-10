# What runs all day must stay small: measures the dock, the desktop and the gadgets' host, beside
# the user's own and out of sight, and fails (exit code 1) when one of them takes more private
# memory than it may.
#
#   scripts\check-memory.ps1 [folder of the programs]
#
# `python scripts\memory-map.py <pid>` says where a process' memory is.

param([string]$Folder = (Join-Path $PSScriptRoot '..\target\release'))

$ErrorActionPreference = 'Stop'
$Folder = (Resolve-Path $Folder).Path
$out = Join-Path ([IO.Path]::GetTempPath()) "crowshell-memory-$PID.txt"
$script:failed = $false

function Compare-Memory([string]$What, $Megabytes, [double]$Most) {
    if ($null -eq $Megabytes) {
        Write-Host ('{0,-44} no answer' -f $What)
        $script:failed = $true
        return
    }
    $over = [double]$Megabytes -gt $Most
    $word = if ($over) { 'TOO MUCH' } else { 'all right' }
    Write-Host ('{0,-44} {1,6:N1} MB, at most {2,4} MB: {3}' -f $What, [double]$Megabytes, $Most, $word)
    if ($over) { $script:failed = $true }
}

function Get-Output([string]$Program, [string[]]$Arguments) {
    $p = Start-Process -FilePath (Join-Path $Folder $Program) -ArgumentList $Arguments `
        -RedirectStandardOutput $out -NoNewWindow -PassThru -Wait
    $null = $p.ExitCode
    Get-Content $out
}

# The dock: idle, after every panel was open twice, and after a busy time.
$lines = Get-Output 'crowshell.exe' @('--measure', '15', '2', '2000') | ForEach-Object {
    try { $_ | ConvertFrom-Json } catch { }
}
function Get-Private([string]$At) {
    ($lines | Where-Object { $_.at -eq $At } | Select-Object -First 1).private_mb
}
Compare-Memory 'Dock, idle' (Get-Private 'idle') 12
Compare-Memory 'Dock, after every panel was open' (Get-Private 'idle after panels') 15
Compare-Memory 'Dock, after 2000 events' (Get-Private 'idle after events') 17
foreach ($l in $lines | Where-Object { $_.opens }) {
    Write-Host ('  {0} opens in {1} ms' -f $l.opens, $l.ms)
}

# The desktop, with the user's icons.
$env:CROWSHELL_MEASURE_DESKTOP = '0,1'
$said = Get-Output 'crowshell-files.exe' @('--desktop') | Select-String '^loaded: ([\d.]+) MB' |
    Select-Object -First 1
$env:CROWSHELL_MEASURE_DESKTOP = $null
$loaded = if ($said) { $said.Matches[0].Groups[1].Value }
Compare-Memory 'Desktop' $loaded 8

# The gadgets: made, but never shown.
$ini = Join-Path ([IO.Path]::GetTempPath()) "crowshell-gadgets-$PID.ini"
[IO.File]::WriteAllText($ini, "[calendar]`n[clock]`n[drives]`n[meter]`n[month]`n")
$env:CROWSHELL_TEST_MONITOR = 'none'
$env:CROWSHELL_GADGETS_FILE = $ini
try {
    $p = Start-Process -FilePath (Join-Path $Folder 'crowshell-gadgets.exe') -PassThru
    Start-Sleep -Seconds 10
    # Between two frames.
    $least = 1..20 | ForEach-Object {
        Start-Sleep -Milliseconds 200
        $p.Refresh()
        $p.PrivateMemorySize64 / 1MB
    } | Measure-Object -Minimum
    Compare-Memory 'Gadgets, five of them' $least.Minimum 13
    Stop-Process -InputObject $p -Confirm:$false
} finally {
    $env:CROWSHELL_TEST_MONITOR = $null
    $env:CROWSHELL_GADGETS_FILE = $null
    Remove-Item $ini, $out -ErrorAction SilentlyContinue
}
if ($script:failed) { exit 1 }
