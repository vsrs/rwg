param(
    [string]$Out = ""
)

$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..\..\..")).Path
$winshot = Join-Path $repoRoot ".claude\skills\win-screenshot\winshot.ps1"
$compose = Join-Path $repoRoot ".claude\skills\win-screenshot\compose.ps1"
$raw = Join-Path $repoRoot "target\shots\project-launcher-windows-raw.png"
if ($Out -eq "") {
    $Out = Join-Path $repoRoot "book\public\images\project-launcher-windows.png"
} elseif (-not [System.IO.Path]::IsPathRooted($Out)) {
    $Out = Join-Path $repoRoot $Out
}

New-Item -ItemType Directory -Force (Split-Path -Parent $Out) | Out-Null
New-Item -ItemType Directory -Force (Split-Path -Parent $raw) | Out-Null

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class LauncherWindow {
    delegate bool EnumProc(IntPtr window, IntPtr data);

    [DllImport("user32.dll")]
    static extern bool EnumWindows(EnumProc callback, IntPtr data);

    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr window, out uint processID);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetClassName(IntPtr window, StringBuilder name, int count);

    [DllImport("user32.dll")]
    static extern bool SetWindowPos(
        IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);

    public static IntPtr Find(uint wantedProcessID) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint processID;
            GetWindowThreadProcessId(window, out processID);
            if (processID != wantedProcessID) return true;
            var name = new StringBuilder(64);
            GetClassName(window, name, name.Capacity);
            if (name.ToString() != "rwg_window_class") return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static void MoveOnScreen(IntPtr window) {
        const uint noSize = 0x0001;
        const uint noOrder = 0x0004;
        SetWindowPos(window, IntPtr.Zero, 120, 120, 0, 0, noSize | noOrder);
    }
}
"@

Push-Location $repoRoot
try {
    cargo build -p rwg-example-project-launcher
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

    $app = Start-Process (Join-Path $repoRoot "target\debug\project-launcher.exe") -PassThru
    try {
        $handle = [IntPtr]::Zero
        for ($i = 0; $i -lt 50; $i++) {
            Start-Sleep -Milliseconds 100
            $handle = [LauncherWindow]::Find([uint32]$app.Id)
            if ($handle -ne [IntPtr]::Zero) { break }
        }
        if ($handle -eq [IntPtr]::Zero) { throw "project launcher has no rwg window" }

        [LauncherWindow]::MoveOnScreen($handle)
        powershell.exe -NoProfile -ExecutionPolicy Bypass -File $winshot `
            -ProcId $app.Id -Out $raw -Wait 800
        if ($LASTEXITCODE -ne 0) { throw "winshot failed" }

        Add-Type -AssemblyName System.Drawing
        $image = [System.Drawing.Bitmap]::FromFile($raw)
        try {
            $cropWidth = $image.Width - 2
            $cropHeight = $image.Height - 2
        } finally {
            $image.Dispose()
        }
        $piece = "$raw|1,1,$cropWidth,$cropHeight|"
        powershell.exe -NoProfile -ExecutionPolicy Bypass -File $compose `
            -Pieces $piece -Out $Out
        if ($LASTEXITCODE -ne 0) { throw "screenshot crop failed" }
    } finally {
        if (-not $app.HasExited) {
            Stop-Process -Id $app.Id
            $app.WaitForExit()
        }
    }
} finally {
    Pop-Location
}
