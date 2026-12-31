<#
Starts a development build of Farpane on a folder of test Macs, clicks and types in its
window, and saves pictures of it. It is for trying the windows with the `fake-mac` program.

It never touches the settings that you use. It stops before it starts anything unless
  - the folder is not one that the real Farpane has or had its Macs in,
  - every Mac in it has an ID that starts with "try-", as a copied one would find your saved
    password and your Mac, and
  - every address is on this PC, or can lead nowhere (.test, .example, .invalid).
Whatever is typed or opened later, Farpane itself connects to nothing beyond this PC then,
looks up no name, and does not search the network.

  tools\try-window.ps1 -Folder C:\Temp\try -Shots C:\Temp\shots -Wide 1080 -High 700 `
    -Do "wait:2000|click:822,655|wait:900|shot:settings"

With portable.txt beside -Program and its folder `data` as -Folder, Farpane has to find that
folder by itself, as out of the portable zip.

Steps, separated by "|": click:x,y  move:x,y  type:text  key:number  wait:ms  shot:name
run:arguments (a second start, with the same folder)  close: (as with the window's X)
window:title (go on in the window with this title, of the same Farpane, once it is there)
size:w,h (of this window, as with -Wide and -High)
pointer: (says which pointer this window has set, and how large it is)
ended:ms (Farpane has to end by itself within that time). Places are in the units of the
design, from the top left of the window. The messages go to that window only, so nothing is
typed into another one, and the keyboard and mouse stay yours. It stops if that window is
gone, unless the next step is wait, window or ended. With -Wide and -High it says how large the
first window really became, and at which scale of Windows.
#>
param(
    [Parameter(Mandatory)][string]$Folder,
    [Parameter(Mandatory)][string]$Shots,
    [string]$Do = "",
    [string]$Arguments = "",
    [string]$Name = "window",
    [int]$Wide = 0,
    [int]$High = 0,
    [string]$Program = (Join-Path $PSScriptRoot "..\target\debug\farpane.exe")
)
$ErrorActionPreference = "Stop"

$Folder = [IO.Path]::GetFullPath($Folder).TrimEnd("\")
$Program = [IO.Path]::GetFullPath($Program)
# Earlier versions had the saved Macs in the second one, and may have left them there.
$reals = foreach ($place in "LocalApplicationData", "ApplicationData") {
    [IO.Path]::GetFullPath((Join-Path ([Environment]::GetFolderPath($place)) "Farpane"))
}
if (Test-Path $Folder) {
    $target = [IO.Directory]::ResolveLinkTarget($Folder, $true)
    if ($target) { $Folder = $target.FullName.TrimEnd("\") }
}
foreach ($real in $reals) {
    if ($Folder -eq $real -or $Folder.StartsWith("$real\", "OrdinalIgnoreCase")) {
        throw "That is the folder of the real Farpane."
    }
}
if ($Arguments -match "--folder" -or $Do -match "--folder") {
    throw "The folder is given once, as -Folder."
}

$here = '^(localhost|127\.\d+\.\d+\.\d+|\[?::1\]?|[^:]+\.(test|example|invalid))\.?(:\d+)?$'
$file = Join-Path $Folder "macs.json"
if (Test-Path $file) {
    foreach ($mac in (Get-Content $file -Raw | ConvertFrom-Json).macs) {
        if ($mac.id -notlike "try-*") { throw "A Mac has an ID that does not start with try-." }
        if ("$($mac.address)".Trim() -and "$($mac.address)".Trim() -notmatch $here) {
            throw "The Mac $($mac.id) has an address that is not on this PC."
        }
    }
}
New-Item -ItemType Directory -Force $Shots | Out-Null

Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class TryWindow {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int t, uint flags);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder text, int most);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr with);
    delegate bool Each(IntPtr h, IntPtr with);
    [StructLayout(LayoutKind.Sequential)] struct Icon { public bool IsIcon; public int X, Y; public IntPtr Mask, Color; }
    [StructLayout(LayoutKind.Sequential)] struct Bitmap { public int Type, Width, Height, Row; public ushort Planes, Bits; public IntPtr Data; }
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint from, uint to, bool attach);
    [DllImport("user32.dll")] static extern IntPtr GetCursor();
    [DllImport("user32.dll")] static extern bool GetIconInfo(IntPtr icon, out Icon info);
    [DllImport("user32.dll")] static extern IntPtr LoadCursor(IntPtr from, IntPtr name);
    [DllImport("gdi32.dll")] static extern int GetObject(IntPtr h, int size, out Bitmap bitmap);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr h);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    /// The pointer that the window's thread has set, wherever the mouse is.
    public static string Pointer(IntPtr h) {
        uint process, thread = GetWindowThreadProcessId(h, out process), here = GetCurrentThreadId();
        if (!AttachThreadInput(here, thread, true)) return "the pointer cannot be read";
        IntPtr set = GetCursor();
        AttachThreadInput(here, thread, false);
        if (set == IntPtr.Zero) return "no pointer";
        if (set == LoadCursor(IntPtr.Zero, (IntPtr)32512)) return "Windows' arrow";
        Icon icon; Bitmap bitmap = new Bitmap();
        if (!GetIconInfo(set, out icon)) return "a pointer that is gone";
        GetObject(icon.Color != IntPtr.Zero ? icon.Color : icon.Mask, Marshal.SizeOf(typeof(Bitmap)), out bitmap);
        DeleteObject(icon.Color); DeleteObject(icon.Mask);
        return "pointer " + set + " of " + bitmap.Width + " x " + bitmap.Height + ", its tip at " + icon.X + ", " + icon.Y;
    }
    public struct Rect { public int Left, Top, Right, Bottom; }
    /// The visible window of this process with this title, or 0.
    public static IntPtr Find(uint process, string title) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, _) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            var text = new StringBuilder(300); GetWindowText(h, text, 300);
            if (owner != process || !IsWindowVisible(h) || text.ToString() != title) return true;
            found = h; return false;
        }, IntPtr.Zero);
        return found;
    }
}
"@
[void][TryWindow]::SetProcessDPIAware()

$folderArgument = "--folder `"$Folder`""
# A portable Farpane finds its folder by itself. One that does not know the file beside it
# would open the real one instead.
$beside = Split-Path $Program
if ((Test-Path "$beside\portable.txt") -and $Folder -eq "$beside\data") {
    $bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Program))
    if (!$bytes.Contains("portable.txt")) { throw "This Farpane does not know portable.txt." }
    $folderArgument = ""
}
# For the programs that are started here. Both are put back at the end.
$before = $env:FARPANE_ONLY_HERE, $env:FARPANE_REAL_SETTINGS
$env:FARPANE_ONLY_HERE = "1"
$env:FARPANE_REAL_SETTINGS = $null
$farpane = Start-Process -FilePath $Program -ArgumentList "$folderArgument $Arguments" -PassThru
try {
    $line = (Get-CimInstance Win32_Process -Filter "ProcessId=$($farpane.Id)").CommandLine
    if ("$line" -and -not $line.Contains($folderArgument)) { throw "It runs without the folder." }
    # A development build has a console too, which comes first and is another program's.
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($farpane.HasExited) { throw "Farpane ended. Another one may run with this folder." }
        if ($watch.Elapsed.TotalSeconds -gt 15) { throw "No window of Farpane came." }
        Start-Sleep -Milliseconds 100
        $farpane.Refresh()
        $window = $farpane.MainWindowHandle
        [uint32]$owner = 0
        [void][TryWindow]::GetWindowThreadProcessId($window, [ref]$owner)
    } until ($window -ne 0 -and $owner -eq $farpane.Id)
    $scale = [TryWindow]::GetDpiForWindow($window) / 96.0

    function Set-Size($wide, $high) {
        [void][TryWindow]::SetWindowPos($window, 0, 40, 40, [int]($wide * $scale), [int]($high * $scale), 0x14)
        Start-Sleep -Milliseconds 1200
        # Farpane or Windows may not allow that size.
        $client = New-Object TryWindow+Rect
        [void][TryWindow]::GetClientRect($window, [ref]$client)
        $got = ($client.Right / $scale), ($client.Bottom / $scale) | ForEach-Object { [math]::Round($_) }
        "asked for $wide x $high, has $($got[0]) x $($got[1]) inside, at $([int]($scale * 100))%"
    }
    if ($Wide) { Set-Size $Wide $High } else { Start-Sleep -Milliseconds 1200 }

    function Save-Shot($shot) {
        $rect = New-Object TryWindow+Rect
        [void][TryWindow]::GetWindowRect($window, [ref]$rect)
        $picture = New-Object System.Drawing.Bitmap ($rect.Right - $rect.Left), ($rect.Bottom - $rect.Top)
        $graphics = [System.Drawing.Graphics]::FromImage($picture)
        $dc = $graphics.GetHdc()
        [void][TryWindow]::PrintWindow($window, $dc, 2)
        $graphics.ReleaseHdc($dc)
        $graphics.Dispose()
        $picture.Save((Join-Path $Shots "$Name-$shot.png"))
        $picture.Dispose()
    }
    function Get-Place($text) {
        $x, $y = $text -split "," | ForEach-Object { [int]([double]$_ * $scale) }
        [IntPtr](($y -shl 16) -bor ($x -band 0xffff))
    }

    foreach ($step in $Do.Split("|", [StringSplitOptions]::RemoveEmptyEntries)) {
        # Windows gives the number of a window that is gone to another one.
        [uint32]$owner = 0
        [void][TryWindow]::GetWindowThreadProcessId($window, [ref]$owner)
        $what, $value = $step -split ":", 2
        $isGone = $farpane.HasExited -or $owner -ne $farpane.Id
        if ($isGone -and $what -notin "wait", "window", "ended") { throw "The window is gone, before $step." }
        switch ($what) {
            "move" { [void][TryWindow]::PostMessage($window, 0x200, 0, (Get-Place $value)) }
            "click" {
                $place = Get-Place $value
                [void][TryWindow]::PostMessage($window, 0x200, 0, $place)
                Start-Sleep -Milliseconds 60
                [void][TryWindow]::PostMessage($window, 0x201, 1, $place)
                Start-Sleep -Milliseconds 40
                [void][TryWindow]::PostMessage($window, 0x202, 0, $place)
            }
            "type" {
                foreach ($letter in $value.ToCharArray()) {
                    [void][TryWindow]::PostMessage($window, 0x102, [int]$letter, 1)
                    Start-Sleep -Milliseconds 15
                }
            }
            "key" {
                # A Shift, Ctrl, Alt or Windows key that you hold counts for this one too.
                foreach ($try in 1..60) {
                    $held = 0x10, 0x11, 0x12, 0x5B, 0x5C | Where-Object { [TryWindow]::GetAsyncKeyState($_) -lt 0 }
                    if (!$held) { break }
                    Start-Sleep -Milliseconds 50
                }
                [void][TryWindow]::PostMessage($window, 0x100, [int]$value, 1)
                Start-Sleep -Milliseconds 30
                [void][TryWindow]::PostMessage($window, 0x101, [int]$value, [IntPtr]0xC0000001L)
            }
            "run" { Start-Process -FilePath $Program -ArgumentList "$folderArgument $value" }
            "wait" { Start-Sleep -Milliseconds ([int]$value) }
            "close" { [void][TryWindow]::PostMessage($window, 0x10, 0, 0) }
            "window" {
                $watch = [Diagnostics.Stopwatch]::StartNew()
                do {
                    if ($farpane.HasExited) { throw "Farpane ended, before $step." }
                    if ($watch.Elapsed.TotalSeconds -gt 15) { throw "There is no window called $value." }
                    Start-Sleep -Milliseconds 100
                    $window = [TryWindow]::Find($farpane.Id, $value)
                } until ($window -ne 0)
                $scale = [TryWindow]::GetDpiForWindow($window) / 96.0
                "$value came after $($watch.ElapsedMilliseconds) ms"
            }
            "pointer" { [TryWindow]::Pointer($window) }
            "size" {
                $wide, $high = $value -split "," | ForEach-Object { [double]$_ }
                Set-Size $wide $high
            }
            "ended" {
                $watch = [Diagnostics.Stopwatch]::StartNew()
                if (-not $farpane.WaitForExit([int]$value)) { throw "Farpane still runs, after $step." }
                "Farpane ended after $($watch.ElapsedMilliseconds) ms, with $($farpane.ExitCode)"
            }
            "shot" { Start-Sleep -Milliseconds 450; Save-Shot $value }
            default { throw "There is no step called $what." }
        }
        Start-Sleep -Milliseconds 80
    }
} finally {
    # Only the one that was started here.
    if (-not $farpane.HasExited) {
        [void]$farpane.CloseMainWindow()
        if (-not $farpane.WaitForExit(4000)) { $farpane.Kill() }
    }
    $env:FARPANE_ONLY_HERE, $env:FARPANE_REAL_SETTINGS = $before
}
