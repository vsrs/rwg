# Run with Windows PowerShell 5.1 after building rwg-example-tree.
param([string]$Exe = "$PSScriptRoot\..\..\..\target\debug\tree.exe", [switch]$Script, [string]$Diagnostics)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -ReferencedAssemblies @([System.Windows.Automation.AutomationElement].Assembly.Location, [System.Windows.Automation.TreeScope].Assembly.Location) @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TreeWindow {
    public static int StructureCount;
    static System.Windows.Automation.StructureChangedEventHandler observer;
    public static void Observe(System.Windows.Automation.AutomationElement table) {
        StructureCount=0;
        observer=(sender,args)=>System.Threading.Interlocked.Increment(ref StructureCount);
        System.Windows.Automation.Automation.AddStructureChangedEventHandler(table,System.Windows.Automation.TreeScope.Subtree,observer);
    }
    public static void StopObserving(System.Windows.Automation.AutomationElement table) {
        if(table!=null && observer!=null) System.Windows.Automation.Automation.RemoveStructureChangedEventHandler(table,observer);
    }
    delegate bool Callback(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int count);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int cmd);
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
function Assert($Condition, [string]$Message) {
    if (!$Condition) { throw $Message }
}
function Until([scriptblock]$Predicate) {
    $deadline=[DateTime]::UtcNow.AddSeconds(30)
    do {
        if (& $Predicate) { return }
        Start-Sleep -Milliseconds 50
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "UIA condition timed out: $Predicate"
}
$launch=@{FilePath=(Resolve-Path -LiteralPath $Exe);WindowStyle='Hidden';PassThru=$true}
if($Script){$launch.ArgumentList='--js'}
if($Diagnostics){$launch.RedirectStandardError=$Diagnostics}
$app=Start-Process @launch
try {
    Write-Output "Started tree PID $($app.Id)"
    Until { [TreeWindow]::Find($app.Id) -ne [IntPtr]::Zero }
    $window=[TreeWindow]::Find($app.Id)
    [TreeWindow]::ShowWindowAsync($window,5) | Out-Null
    $root=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    function FindId([string]$id) {
        $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id)
        $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    }
    Until { $null -ne (FindId 'files') }
    $tree=FindId 'files'
    Until { $tree.Current.ClassName -match '^rwg.virtual-tree:\d+:\d+:1000$' }
    Assert ($tree.Current.ControlType -eq [System.Windows.Automation.ControlType]::Tree) 'incorrect tree role'
    Assert ($tree.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern).Current.CanSelectMultiple) 'multiple selection unavailable'
    (FindId 'last').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    $fileCondition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'File 1000.rs')
    Until { $null -ne $tree.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$fileCondition) }
    Write-Output 'Stable-ID reveal published the last file'
    $container=$tree.GetCurrentPattern([System.Windows.Automation.ItemContainerPattern]::Pattern)
    $first=$container.FindItemByProperty($null,$null,$null)
    Assert ($first.Current.Name -eq 'Folder 0001') 'offscreen discovery lost its label'
    $before=$first.GetRuntimeId() -join ','
    $second=$container.FindItemByProperty($first,$null,$null)
    Assert ($second.Current.Name -eq 'Folder 0002') 'sibling enumeration lost source order'
    $first.GetCurrentPattern([System.Windows.Automation.VirtualizedItemPattern]::Pattern).Realize()
    Assert (($first.GetRuntimeId() -join ',') -eq $before) 'runtime identity changed after realization'
    $first.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $childCondition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty,'File 0001.rs')
    Until { $null -ne $tree.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$childCondition) }
    $child=$tree.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$childCondition)
    $parent=[System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($child)
    Assert ($parent.Current.Name -eq 'Folder 0001') 'flat DOM leaked into logical parentage'
    $select=$child.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $select.Select();Until { $select.Current.IsSelected }
    Write-Output 'Offscreen realization, logical parentage and selection passed'
    $old=$tree.Current.ClassName
    (FindId 'refresh').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Until { $tree.Current.ClassName -ne $old }
    $stale=$false
    try { $first.GetCurrentPattern([System.Windows.Automation.VirtualizedItemPattern]::Pattern).Realize() } catch { $stale=$true }
    Assert $stale 'old-generation proxy survived refresh'
    Write-Output 'PASS: Tree/TreeItem roles, multiple selection, unloaded discovery, sibling enumeration, stable runtime IDs, realization, expand, ancestry and stale generations'
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id }
}
