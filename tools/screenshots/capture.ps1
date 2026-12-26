# Captures the README screenshots on Windows: builds the demo workbook,
# opens it in axcel once in each appearance, sizes the window to 1280 by
# 800 logical pixels and saves assets/screenshots/{light,dark}.png.
#
#   pwsh tools/screenshots/capture.ps1 [-Axcel path\to\axcel.exe]
#
# Needs uv (for openpyxl). The window is asked to print itself, so another
# window over it does not end up in the picture; look at both files all the
# same.

param(
    [string]$Axcel = ""
)

$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\.."
if (-not $Axcel) {
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
    $Axcel = Join-Path $target "release\axcel.exe"
}
if (-not (Test-Path $Axcel)) { throw "no axcel at $Axcel; run cargo build --release first" }

$work = Join-Path ([IO.Path]::GetTempPath()) "axcel-screenshots"
New-Item -ItemType Directory -Force $work | Out-Null
$book = Join-Path $work "demo.xlsx"
uv run -q --with openpyxl "$root\tools\screenshots\demo.py" $book
if ($LASTEXITCODE) { throw "demo.py failed" }

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public class AxcelShot {
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  public struct RECT { public int L, T, R, B; }
}
"@
[AxcelShot]::SetProcessDPIAware() | Out-Null

$out = Join-Path $root "assets\screenshots"
New-Item -ItemType Directory -Force $out | Out-Null
# A process of its own: a axcel already running would take the file and
# leave this one with no window.
$env:AXCEL_SINGLE_INSTANCE = "0"
foreach ($appearance in "light", "dark") {
    $env:AXCEL_APPEARANCE = $appearance
    $p = Start-Process $Axcel -ArgumentList "`"$book`"" -PassThru
    try {
        $h = [IntPtr]::Zero
        for ($i = 0; $i -lt 60 -and $h -eq [IntPtr]::Zero; $i++) {
            Start-Sleep -Milliseconds 500
            $p.Refresh()
            $h = $p.MainWindowHandle
        }
        if ($h -eq [IntPtr]::Zero) { throw "axcel opened no window" }
        $scale = [AxcelShot]::GetDpiForWindow($h) / 96
        [AxcelShot]::SetWindowPos($h, [IntPtr]::Zero, 40, 40, [int](1280 * $scale), [int](800 * $scale), 0x0040) | Out-Null
        # The window draws its title bar greyed unless it is the active
        # one. Ask for the foreground, and tell the window it is active in
        # case the system does not give it (it does not while another
        # program is being used).
        [AxcelShot]::SetForegroundWindow($h) | Out-Null
        Start-Sleep -Seconds 3
        [AxcelShot]::PostMessage($h, 0x0006, [IntPtr]1, [IntPtr]::Zero) | Out-Null
        Start-Sleep -Seconds 1
        # The window prints itself (PW_RENDERFULLCONTENT), whatever lies
        # over it on the screen.
        $w = New-Object AxcelShot+RECT
        [AxcelShot]::GetWindowRect($h, [ref]$w) | Out-Null
        $whole = New-Object System.Drawing.Bitmap ($w.R - $w.L), ($w.B - $w.T)
        $g = [System.Drawing.Graphics]::FromImage($whole)
        $dc = $g.GetHdc()
        $printed = [AxcelShot]::PrintWindow($h, $dc, 2)
        $g.ReleaseHdc($dc)
        $g.Dispose()
        if (-not $printed) { throw "the window did not print itself" }
        # The frame without the invisible resize border (DWMWA_EXTENDED_FRAME_BOUNDS).
        $r = New-Object AxcelShot+RECT
        [AxcelShot]::DwmGetWindowAttribute($h, 9, [ref]$r, 16) | Out-Null
        $frame = New-Object System.Drawing.Rectangle ($r.L - $w.L), ($r.T - $w.T), ($r.R - $r.L), ($r.B - $r.T)
        $bmp = $whole.Clone($frame, $whole.PixelFormat)
        $whole.Dispose()
        $file = Join-Path $out "$appearance.png"
        $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
        Write-Output $file
    } finally {
        Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
    }
}
Remove-Item Env:AXCEL_APPEARANCE
