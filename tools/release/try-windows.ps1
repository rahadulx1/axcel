# Opens a made-up workbook in an installed Axcel, works in it with the
# keyboard and keeps a picture of each step. Fails when Axcel closes or does
# not open a window. For a runner or a spare desktop: it takes the keyboard
# while it runs, and stops when another program's window comes in front.
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -Namespace Axcel -Name Window -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
'@
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# Settings of its own, dark, so nobody's are read or changed.
$config = Join-Path ([IO.Path]::GetTempPath()) "axcel-try-$PID"
New-Item -ItemType Directory -Force $config | Out-Null
$env:AXCEL_CONFIG_DIR = $config
$env:AXCEL_APPEARANCE = 'dark'

$random = [Random]::new(42)
$regions = 'North', 'South', 'East', 'West', 'Central'
$rows = foreach ($i in 1..20000) {
    '{0},{1},user{2}@example.com,{3}' -f $i, $regions[$random.Next(5)], $random.Next(100000), $random.Next(5, 500)
}
$file = Join-Path $config 'orders.csv'
[IO.File]::WriteAllLines($file, [string[]](@('ID,Region,Email address of the customer,Price') + $rows))

$app = Start-Process $Exe -ArgumentList "`"$file`"" -PassThru

# Whether the window that would get the keys is Axcel's.
function Test-InFront {
    [uint32] $process = 0
    [Axcel.Window]::GetWindowThreadProcessId([Axcel.Window]::GetForegroundWindow(), [ref] $process) | Out-Null
    $process -eq $app.Id
}

function Send-Keys([string] $name, [string] $keys) {
    if (-not (Test-InFront)) {
        (New-Object -ComObject WScript.Shell).AppActivate($app.Id) | Out-Null
        Start-Sleep -Milliseconds 500
        if (-not (Test-InFront)) { throw "Another window is in front of Axcel at '$name'" }
    }
    [Windows.Forms.SendKeys]::SendWait($keys)
}

function Step([string] $name, [string] $keys, [int] $wait = 1500) {
    if ($keys) { Send-Keys $name $keys }
    Start-Sleep -Milliseconds $wait
    $app.Refresh()
    if ($app.HasExited) { throw "Axcel closed at '$name' with code $($app.ExitCode)" }
    $bounds = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = [Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
    $graphics = [Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($bounds.Location, [Drawing.Point]::Empty, $bounds.Size)
    $picture.Save((Join-Path $Out "$name.png"))
    $graphics.Dispose()
    $picture.Dispose()
    Write-Host ("{0}: window '{1}', {2:N0} MB, {3:N1} s of CPU" -f $name, $app.MainWindowTitle, ($app.WorkingSet64 / 1MB), $app.CPU)
}

try {
    Step '1-opened' '' 10000
    if ($app.MainWindowHandle -eq 0) { throw 'Axcel opened no window' }
    (New-Object -ComObject WScript.Shell).AppActivate($app.Id) | Out-Null
    # Load, in the Text Import dialog.
    Step '2-loaded' '{ENTER}' 4000
    Step '3-filter-on' '^+l'
    # Along to Region, its filter's menu, a search, OK.
    Step '4-filter-menu' '{RIGHT}%{DOWN}'
    Step '5-filter-search' 'North'
    Step '6-filtered' '{ENTER}'
    Step '7-all-selected' '^a'
    # Home, Format, AutoFit Column Width.
    Step '8-home-keys' '%h'
    Step '9-format-menu' 'o'
    Step '10-fitted' 'i' 3000
    Step '11-copied' '^c'
    # Clearing with a filter on leaves the rows it hides.
    Step '12-cleared' '{ESC}^{HOME}{RIGHT}{DOWN}+{DOWN 9}{DEL}'
    Step '13-filter-off' '^+l' 3000
}
finally {
    if (-not $app.HasExited) { $app.Kill() }
    $log = Join-Path $config 'recovery\crash.log'
    if (Test-Path $log) { Copy-Item $log $Out; Get-Content $log }
}
