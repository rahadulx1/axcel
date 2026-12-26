# Measures Axcel on Windows and keeps the numbers under <target>/perf/<label>,
# to compare a change with what was there before:
#
#   tools/perf/windows.ps1 -Label before
#   tools/perf/windows.ps1 -Label after -Against before
#
# -Workbook measures a workbook of yours instead of the one it makes; it is
# read, never written, and its name is not kept. -SkipApp leaves out the part
# that opens a window. Works in Windows PowerShell 5.1 and PowerShell 7.
param(
    [Parameter(Mandatory)] [ValidatePattern('^[\w.-]+$')] [string] $Label,
    [string] $Against,
    [string] $Workbook,
    [int] $Rows = 100000,
    [int] $Runs = 3,
    [switch] $SkipApp
)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')

# Runs a program, stopping the script when it fails.
function Invoke-Checked([string] $program, [string[]] $arguments) {
    & $program @arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$program $arguments ended with $LASTEXITCODE" }
}

$target = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$perf = Join-Path $target 'perf'
$out = Join-Path $perf $Label
New-Item -ItemType Directory -Force $out | Out-Null

Invoke-Checked cargo @('build', '--release', '--locked', '-p', 'axcel_io', '--example', 'stress', '--example', 'perf_check')
if (-not $SkipApp) { Invoke-Checked cargo @('build', '--release', '--locked', '-p', 'axcel') }
$stress = Join-Path $target 'release\examples\stress.exe'

if ($Workbook) {
    $file = (Resolve-Path $Workbook).Path
}
else {
    $file = Join-Path $perf "made-$Rows.xlsx"
    if (-not (Test-Path $file)) { Invoke-Checked $stress @('make', $file, "$Rows") }
}

# What the numbers were taken on, without names of people or machines.
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$system = Get-CimInstance Win32_OperatingSystem
$plan = "$(powercfg /getactivescheme)" -replace '^.*\((.*)\).*$', '$1'
$power = (Get-CimInstance Win32_Battery -ErrorAction SilentlyContinue | Select-Object -First 1).BatteryStatus
$lines = @(
    "commit      $(git rev-parse --short HEAD)$(if (git status --porcelain) { ' with changes' })"
    "processor   $($cpu.Name.Trim()), $($cpu.NumberOfCores) cores, $($cpu.NumberOfLogicalProcessors) threads"
    "memory      {0:N0} MB, {1:N0} MB free" -f ($system.TotalVisibleMemorySize / 1KB), ($system.FreePhysicalMemory / 1KB)
    "windows     $($system.Caption) $($system.Version)"
    "power       $plan$(if ($power -eq 1) { ', on battery: plug it in' })"
    "graphics    $((Get-CimInstance Win32_VideoController).Name -join '; ')"
    "workbook    $(if ($Workbook) { 'one given' } else { "made, $Rows rows" }), {0:N1} MB" -f ((Get-Item $file).Length / 1MB)
)
$lines | Tee-Object (Join-Path $out 'machine.txt') | Out-Host

Write-Host "`n== Performance budget"
& (Join-Path $target 'release\examples\perf_check.exe') | Tee-Object (Join-Path $out 'budget.txt') | Out-Host
if ($LASTEXITCODE -ne 0) { Write-Warning 'The budget is missed: see the lines marked SLOW.' }

Write-Host "`n== Large workbook"
$tsv = Join-Path $out 'stress.tsv'
& $stress run $file --runs $Runs --tsv $tsv | Tee-Object (Join-Path $out 'stress.txt') | Out-Host
$wrong = $LASTEXITCODE -ne 0

# The most memory a process has had, while it runs.
function Read-Peak($process) {
    $process.Refresh()
    if (-not $process.HasExited) { $process.PeakWorkingSet64 / 1MB }
}

$memory = [ordered]@{}
$load = Start-Process $stress -ArgumentList 'load', "`"$file`"" -PassThru -WindowStyle Hidden
$peak = 0
while (-not $load.HasExited) {
    $now = Read-Peak $load
    if ($now -gt $peak) { $peak = $now }
    Start-Sleep -Milliseconds 20
}
$memory['peak memory, opening (MB)'] = $peak

if (-not $SkipApp) {
    Write-Host "`n== The app"
    # Settings of its own, so nobody's are read or changed.
    $config = Join-Path $perf 'config'
    New-Item -ItemType Directory -Force $config | Out-Null
    $settings = @{ AXCEL_CONFIG_DIR = $config; AXCEL_SINGLE_INSTANCE = '0' }
    $exe = Join-Path $target 'release\axcel.exe'

    function Start-Axcel([string[]] $arguments, [string] $errors) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $options = @{ FilePath = $exe; PassThru = $true; RedirectStandardError = $errors }
        if ($arguments) { $options.ArgumentList = $arguments }
        $app = Start-Process @options
        while ($app.MainWindowHandle -eq 0) {
            if ($app.HasExited) { throw "Axcel ended with $($app.ExitCode)" }
            if ($clock.Elapsed.TotalSeconds -gt 60) { $app.Kill(); throw 'Axcel opened no window' }
            Start-Sleep -Milliseconds 5
            $app.Refresh()
        }
        $app, $clock.Elapsed.TotalMilliseconds
    }

    $were = @{}
    foreach ($name in @($settings.Keys) + 'AXCEL_FRAME_STATS', 'AXCEL_TIME_COMMANDS') {
        $were[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    $app = $null
    try {
        foreach ($name in $settings.Keys) { [Environment]::SetEnvironmentVariable($name, $settings[$name]) }

        # An empty workbook: how soon there is a window, and what it costs to
        # leave open.
        $starts = foreach ($i in 1..5) {
            $app, $ms = Start-Axcel @() (Join-Path $out 'app-empty.txt')
            if ($i -lt 5) { $app.Kill(); $app.WaitForExit() }
            $ms
        }
        $memory['window opens (ms)'] = ($starts | Sort-Object)[2]
        Start-Sleep 5
        $app.Refresh()
        $memory['empty workbook (MB)'] = $app.WorkingSet64 / 1MB
        $before = $app.TotalProcessorTime.TotalMilliseconds
        Start-Sleep 10
        $app.Refresh()
        $memory['processor when idle (ms per s)'] = ($app.TotalProcessorTime.TotalMilliseconds - $before) / 10
        $app.Kill(); $app.WaitForExit()

        # The large one, scrolling a row a frame. Leave its window in front.
        $env:AXCEL_FRAME_STATS = '1'
        $frames = Join-Path $out 'frames.txt'
        $app, $null = Start-Axcel @("`"$file`"") $frames
        Start-Sleep 30
        $app.Refresh()
        $memory['large workbook (MB)'] = $app.WorkingSet64 / 1MB
        $memory['peak memory, app (MB)'] = $app.PeakWorkingSet64 / 1MB
        $app.Kill(); $app.WaitForExit()
        $shown = @(Get-Content $frames | Where-Object { $_ -match '^frames:' } | Select-Object -Last 5)
        if ($shown) { $shown | Out-Host } else { Write-Warning 'No frames were timed: was the window covered?' }

        # Commands over the whole sheet: how long each takes, and the longest
        # the window did not answer. The app closes itself, saving nothing.
        $env:AXCEL_FRAME_STATS = $null
        $env:AXCEL_TIME_COMMANDS = '1'
        $commands = Join-Path $out 'commands.txt'
        $app, $null = Start-Axcel @("`"$file`"") $commands
        if (-not $app.WaitForExit(600000)) { throw 'The commands were not done in ten minutes' }
        $timed = @(Get-Content $commands | Where-Object { $_ -match '^command: ' })
        if ($timed.Count -ne 29) { throw "Only $($timed.Count) of 29 commands were timed: see $commands" }
        foreach ($line in $timed) {
            $name, $took, $held = ($line -replace '^command: ') -split "`t"
            $memory["$name (ms)"] = [double]::Parse($took, [Globalization.CultureInfo]::InvariantCulture)
            $memory["window held by $name (ms)"] = [double]::Parse($held, [Globalization.CultureInfo]::InvariantCulture)
        }
    }
    finally {
        if ($app -and -not $app.HasExited) { $app.Kill() }
        foreach ($name in $were.Keys) { [Environment]::SetEnvironmentVariable($name, $were[$name]) }
    }
}

# In the same form as the times, so that both compare alike.
$culture = [Globalization.CultureInfo]::InvariantCulture
$table = @("step`tfastest_ms`tmedian_ms") + @($memory.GetEnumerator() | ForEach-Object {
        $n = ([double] $_.Value).ToString('F1', $culture)
        "$($_.Key)`t$n`t$n"
    })
[IO.File]::WriteAllLines((Join-Path $out 'app.tsv'), [string[]] $table)
$memory.GetEnumerator() | ForEach-Object { '{0,-42}{1,12:N1}' -f $_.Key, $_.Value } | Out-Host

if ($Against) {
    $was = Join-Path $perf $Against
    Write-Host "`n== $Against to $Label"
    $(& $stress compare (Join-Path $was 'stress.tsv') $tsv
        ''
        & $stress compare (Join-Path $was 'app.tsv') (Join-Path $out 'app.tsv')) |
        Tee-Object (Join-Path $out 'compared.md') | Out-Host
}
Write-Host "`nKept in $out"
if ($wrong) { throw 'Some results came out wrong: see the lines marked WRONG.' }
