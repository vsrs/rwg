# Native WM_MOUSEWHEEL regression; run with Windows PowerShell 5.1.
param([string]$Exe = "$PSScriptRoot\..\..\..\target\debug\tree.exe", [switch]$Script, [string]$Diagnostics)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TreeWheelWindow {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    public static bool Wheel(IntPtr window,int delta,int x,int y) {
        uint wp=(uint)(ushort)(short)delta << 16;
        int lp=unchecked((int)((uint)(ushort)x | ((uint)(ushort)y << 16)));
        return PostMessage(window,0x020A,new IntPtr((long)wp),new IntPtr(lp));
    }
    delegate bool Callback(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int count);
    public static IntPtr Find(uint pid) {
        IntPtr found=IntPtr.Zero;
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h,out owner);
            var name=new StringBuilder(128); GetClassName(h,name,128);
            if(owner==pid && name.ToString()=="rwg_window_class") {found=h;return false;}
            return true;
        },IntPtr.Zero);
        return found;
    }
}
'@
[TreeWheelWindow]::SetProcessDPIAware() | Out-Null
function Until([scriptblock]$predicate) {
    $deadline=[DateTime]::UtcNow.AddSeconds(10)
    do { if (& $predicate) {return}; Start-Sleep -Milliseconds 30 } while([DateTime]::UtcNow -lt $deadline)
    throw 'Timed out waiting for the native tree'
}
$launch=@{FilePath=(Resolve-Path -LiteralPath $Exe);WindowStyle='Hidden';PassThru=$true}
$launch.ArgumentList=@('--wheel-test')
if($Script){$launch.ArgumentList+='--js'}
$repo=(Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$wheelLog=Join-Path $repo "target\tree-wheel-input-$([Guid]::NewGuid().ToString('N')).txt"
$launch.RedirectStandardOutput=$wheelLog
if($Diagnostics){$launch.RedirectStandardError=$Diagnostics}
$app=Start-Process @launch
try {
    Until { [TreeWheelWindow]::Find($app.Id) -ne [IntPtr]::Zero }
    $window=[TreeWheelWindow]::Find($app.Id)
    [TreeWheelWindow]::ShowWindowAsync($window,4) | Out-Null
    $root=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'files')
    $script:tree=$null
    Until { $script:tree=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition); $null -ne $script:tree }
    Until { $script:tree.Current.BoundingRectangle.Height -gt 0 }
    function Read-Offset {
        $lines=@(Get-Content -LiteralPath $wheelLog -ErrorAction SilentlyContinue | Where-Object {$_ -match '^TREE_WHEEL '})
        if($lines.Count -eq 0){return 0.0}
        return [double]::Parse($lines[-1].Substring(11),[System.Globalization.CultureInfo]::InvariantCulture)
    }
    $rect=$script:tree.Current.BoundingRectangle
    $x=[int]($rect.X+$rect.Width*0.5)
    $y=[int]($rect.Y+$rect.Height*0.5)
    foreach($direction in @(-120,120)) {
        for($notch=0;$notch -lt 5;$notch++) {
            if(-not [TreeWheelWindow]::Wheel($window,$direction,$x,$y)){throw 'WM_MOUSEWHEEL delivery failed'}
            Start-Sleep -Milliseconds 25
        }
        if($direction -lt 0) {
            Until { (Read-Offset) -gt 200.0 }
            Start-Sleep -Milliseconds 200
            "Wheel down: $(Read-Offset) px"
        } else {
            Until { (Read-Offset) -lt 1.0 }
            "Wheel up: $(Read-Offset) px"
        }
    }
    'PASS: five native WM_MOUSEWHEEL notches advance the virtual tree and reverse to the top'
} finally {
    if(-not $app.HasExited){Stop-Process -Id $app.Id}
}
