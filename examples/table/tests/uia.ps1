# Run with Windows PowerShell 5.1 after building rwg-example-table.
param([string]$Exe = "$PSScriptRoot\..\..\..\target\debug\table.exe", [switch]$Script, [string]$Diagnostics)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -ReferencedAssemblies @([System.Windows.Automation.AutomationElement].Assembly.Location, [System.Windows.Automation.TreeScope].Assembly.Location) @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TableWindow {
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
$expectedCount=if($Script){5001}else{100001}
$targetRow=if($Script){3751}else{75001}
$expectedName=if($Script){'Record 003750'}else{'Record 075000'}
$app=Start-Process @launch
try {
    Write-Output "Started table PID $($app.Id)"
    Until { [TableWindow]::Find($app.Id) -ne [IntPtr]::Zero }
    $window=[TableWindow]::Find($app.Id)
    [TableWindow]::ShowWindowAsync($window,5) | Out-Null
    $root=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'records')
    Until { $null -ne $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition) }
    $table=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    $grid=$table.GetCurrentPattern([System.Windows.Automation.GridPattern]::Pattern)
    Until { $grid.Current.RowCount -eq $expectedCount }
    Assert ($grid.Current.ColumnCount -eq 2) 'incorrect source column count'
    Write-Output 'Source counts published'
    $cell=$grid.GetItem($targetRow,1)
    $before=$cell.GetRuntimeId() -join ','
    $virtual=$cell.GetCurrentPattern([System.Windows.Automation.VirtualizedItemPattern]::Pattern)
    $virtual.Realize()
    Write-Output 'Offscreen cell realized'
    Assert ($cell.Current.Name -eq $expectedName) 'realized cell has no accessible name'
    Assert (($cell.GetRuntimeId() -join ',') -eq $before) 'runtime identity changed after realization'
    $item=$cell.GetCurrentPattern([System.Windows.Automation.GridItemPattern]::Pattern)
    Assert ($item.Current.Row -eq $targetRow -and $item.Current.Column -eq 1) 'incorrect logical position'
    $headers=$cell.GetCurrentPattern([System.Windows.Automation.TableItemPattern]::Pattern).Current.GetColumnHeaderItems()
    Assert ($headers.Count -gt 0 -and $headers[0].Current.Name -eq 'Value') 'missing column association'
    $row=[System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($cell)
    $selection=$row.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $selection.Select()
    Until { $selection.Current.IsSelected }
    Write-Output 'Selected realized row'
    $cell.GetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern).ScrollIntoView()
    Until { !$cell.Current.IsOffscreen }
    Start-Sleep -Milliseconds 300
    [TableWindow]::Observe($table)
    $container=$table.GetCurrentPattern([System.Windows.Automation.ItemContainerPattern]::Pattern)
    $first=$container.FindItemByProperty($null,$null,$null)
    Assert ($null -ne $first) 'ItemContainer did not enumerate its first row'
    Until { [TableWindow]::StructureCount -gt 0 }
    $first.GetCurrentPattern([System.Windows.Automation.VirtualizedItemPattern]::Pattern).Realize()
    Write-Output 'ItemContainer row realized'
    Assert ($first.Current.Name -match 'Record 000000') 'enumerated row did not realize'
    $oldGeneration=$table.Current.ClassName
    $grid.GetItem(0,1).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Until { $table.Current.ClassName -ne $oldGeneration }
    $stale=$false
    try { $virtual.Realize() } catch { $stale=$true }
    Assert $stale 'old-view placeholder survived a source sort'
    Write-Output 'PASS: counts, offscreen realization, stable runtime ID, names, headers, selection, scrolling, ItemContainer, structure events and stale views'
} finally {
    [TableWindow]::StopObserving($table)
    if (!$app.HasExited) { Stop-Process -Id $app.Id }
}
