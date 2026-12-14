# Run with Windows PowerShell 5.1 after building rwg-example-tree.
param([string]$Exe = "$PSScriptRoot\..\..\..\target\debug\tree.exe", [switch]$Script, [string]$Diagnostics, [switch]$Shots)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
Add-Type -ReferencedAssemblies @([System.Windows.Automation.AutomationElement].Assembly.Location, [System.Windows.Automation.TreeScope].Assembly.Location) @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TreeWindow {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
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
    Write-Output "Started keyboard tree PID $($app.Id)"
    Until { [TreeWindow]::Find($app.Id) -ne [IntPtr]::Zero }
    $window=[TreeWindow]::Find($app.Id)
    [TreeWindow]::ShowWindowAsync($window,5) | Out-Null
    [TreeWindow]::SetForegroundWindow($window) | Out-Null
    $root=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'files')
    Until { $null -ne $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition) }
    $tree=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    $selection=$tree.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern)
    function Names { (($selection.Current.GetSelection() | ForEach-Object {$_.Current.Name}) | Sort-Object) -join '|' }
    function Send([string]$Keys) {
        [TreeWindow]::SetForegroundWindow($window) | Out-Null
        Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ProcessId -eq $app.Id }
        [System.Windows.Forms.SendKeys]::SendWait($Keys)
    }
    function Key([string]$Keys,[string]$Expected) {
        Send $Keys
        Until { (Names) -eq $Expected }
        Write-Output "$Keys -> $(Names); focus=$([System.Windows.Automation.AutomationElement]::FocusedElement.Current.Name)"
    }
    $tree.SetFocus()
    Start-Sleep -Milliseconds 200
    Send '{HOME}{RIGHT}{DOWN}{DOWN}{F2}'
    Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ProcessId -eq $app.Id -and [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ControlType -eq [System.Windows.Automation.ControlType]::Edit }
    $fastEditor=[System.Windows.Automation.AutomationElement]::FocusedElement
    Assert ($fastEditor.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -eq 'File 0002.rs') 'consecutive keys edited the wrong item'
    Send '{ESC}{HOME}{LEFT}'
    Until { (Names) -eq 'Folder 0001' }
    Write-Output 'Consecutive keys and deferred F2 passed'
    Key '{HOME}' 'Folder 0001'
    Key '{RIGHT}' 'Folder 0001'
    Key '{DOWN}' 'File 0001.rs'
    Key '{DOWN}' 'File 0002.rs'
    Key '{UP}' 'File 0001.rs'
    Key '{LEFT}' 'Folder 0001'
    Key '{LEFT}' 'Folder 0001'
    Key '{RIGHT}' 'Folder 0001'
    Key '{RIGHT}' 'File 0001.rs'
    Key '+{DOWN}' 'File 0001.rs|File 0002.rs'
    Key '^{DOWN}' 'File 0001.rs|File 0002.rs'
    Key '^ ' 'File 0001.rs|File 0002.rs|File 0003.rs'
    if ($Shots) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\..\..\..\.claude\skills\win-screenshot\winshot.ps1" -ProcId $app.Id -Out tree-focused.png
        Assert ($LASTEXITCODE -eq 0) 'tree screenshot failed'
    }
    Send '{F2}'
    Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ProcessId -eq $app.Id -and [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ControlType -eq [System.Windows.Automation.ControlType]::Edit }
    $editor=[System.Windows.Automation.AutomationElement]::FocusedElement
    Write-Output "F2 -> editor value=$($editor.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value)"
    Send '^a'
    Send 'Renamed'
    Until { $editor.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -eq 'Renamed' }
    Send '{ENTER}'
    Until { (Names) -eq 'File 0001.rs|File 0002.rs|Renamed' }
    Write-Output "Enter -> $(Names)"
    Send '{F2}'
    Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ProcessId -eq $app.Id -and [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ControlType -eq [System.Windows.Automation.ControlType]::Edit }
    $editor=[System.Windows.Automation.AutomationElement]::FocusedElement
    Send '^a'
    Send 'Discarded'
    Until { $editor.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -eq 'Discarded' }
    Send '{ESC}'
    Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ProcessId -eq $app.Id -and [System.Windows.Automation.AutomationElement]::FocusedElement.Current.ControlType -eq [System.Windows.Automation.ControlType]::TreeItem }
    Assert ((Names) -eq 'File 0001.rs|File 0002.rs|Renamed') 'Escape changed the accepted name'
    $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'static')
    $tree=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    $selection=$tree.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern)
    $tree.SetFocus();Start-Sleep -Milliseconds 150
    Key '{HOME}' 'Project'
    Key '{DOWN}' 'src'
    Key '{DOWN}' 'lib.rs'
    Key '{DOWN}' 'main.rs'
    Key '{DOWN}' 'tests'
    Key '{RIGHT}' 'tests'
    Key '{DOWN}' 'native.rs'
    Key '{LEFT}' 'tests'
    Key '{LEFT}' 'tests'
    Key '{UP}' 'main.rs'
    Key '^{UP}' 'main.rs'
    Key '^ ' 'lib.rs|main.rs'
    Key '{HOME}{DOWN}{DOWN}{DOWN}' 'main.rs'
    Write-Output 'Static tree and consecutive keydowns passed'
    $condition=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'notes')
    $notes=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    $notes.SetFocus()
    Until { [System.Windows.Automation.AutomationElement]::FocusedElement.Current.AutomationId -eq 'notes' }
    Send '^a'
    Send 'Caret'
    $value=$notes.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    Until { $value.Current.Value -eq 'Caret' }
    Send '+{LEFT}'
    $text=$notes.GetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern)
    Until { $text.GetSelection()[0].GetText(-1) -eq 't' }
    if ($Shots) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\..\..\..\.claude\skills\win-screenshot\winshot.ps1" -ProcId $app.Id -Out textarea-focused.png
        Assert ($LASTEXITCODE -eq 0) 'textarea screenshot failed'
    }
    Write-Output 'Textarea focus, input and selection passed'
    Write-Output 'PASS: arrows, disclosure, Shift/Ctrl selection, Ctrl+Space, F2, commit and cancel through real keyboard input'
} catch {
    Write-Output "Failure selection=$(Names)"
    $focused=[System.Windows.Automation.AutomationElement]::FocusedElement
    if($focused.Current.ProcessId -eq $app.Id) {
        Write-Output "Failure focus=$($focused.Current.Name) type=$($focused.Current.ControlType.ProgrammaticName)"
        try { Write-Output "Failure value=$($focused.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value)" } catch {}
    }
    throw
} finally { if (!$app.HasExited) { Stop-Process -Id $app.Id } }
