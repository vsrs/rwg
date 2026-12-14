# Run from the repository root after building rwg-example-system-dialogs.
# Windows PowerShell 5.1. All messages target windows of the process we start.
param([string]$Action = 'all', [string]$ModeFilter = '*', [switch]$Snapshots)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if ($Snapshots) { Add-Type -AssemblyName System.Drawing }
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FileDialogCheck {
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
 public delegate bool Callback(IntPtr hwnd, IntPtr data);
 [DllImport("user32.dll")] static extern bool EnumWindows(Callback cb, IntPtr data);
 [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr root, Callback cb, IntPtr data);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int size);
 [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr hwnd);
 [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr hwnd);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
 [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr hwnd);
 [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hwnd, uint command);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
 [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW", CharSet=CharSet.Unicode)]
 public static extern IntPtr SendText(IntPtr hwnd, uint msg, IntPtr w, string text, uint flags, uint timeout, out IntPtr result);
 [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW")]
 public static extern IntPtr SendValue(IntPtr hwnd, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
 public static IntPtr Dialog(int pid) {
  IntPtr found=IntPtr.Zero;
  EnumWindows((h,d)=>{
   uint p; GetWindowThreadProcessId(h,out p);
   if(p==pid && IsWindowVisible(h)) { var n=new StringBuilder(100); GetClassName(h,n,100); if(n.ToString()=="#32770") {found=h;return false;} }
   return true;
  },IntPtr.Zero);
  return found;
 }
 public static IntPtr Filename(IntPtr dialog) {
  IntPtr found=IntPtr.Zero;
  EnumChildWindows(dialog,(h,d)=>{
   var n=new StringBuilder(100); GetClassName(h,n,100);
   if(n.ToString()=="Edit" && IsWindowVisible(h)) {
    for(var p=h;p!=IntPtr.Zero && p!=dialog;p=GetParent(p)) {
     if(GetDlgCtrlID(p)==1148 || GetDlgCtrlID(h)==1001 || GetDlgCtrlID(h)==1152) {found=h;return false;}
    }
   }
   return true;
  },IntPtr.Zero);
  return found;
 }
 public static IntPtr Prompt(int pid, IntPtr owner) {
  IntPtr found=IntPtr.Zero;
  EnumWindows((h,d)=>{
   uint p; GetWindowThreadProcessId(h,out p);
   if(p==pid && GetWindow(h,4)==owner) {
    var n=new StringBuilder(100); GetClassName(h,n,100);
    if(n.ToString()=="#32770") {found=h;return false;}
   }
   return true;
  },IntPtr.Zero);
  return found;
 }
}
"@
if ($Snapshots) { [FileDialogCheck]::SetProcessDPIAware() | Out-Null }

function Select-FolderItems([IntPtr]$dialog, [string]$directory, [string[]]$names) {
 $edit = [FileDialogCheck]::Filename($dialog)
 if ($edit -eq [IntPtr]::Zero) { throw 'No folder editor' }
 [IntPtr]$answer = [IntPtr]::Zero
 if ([FileDialogCheck]::SendText($edit, 0xC, [IntPtr]::Zero, $directory, 2, 3000, [ref]$answer) -eq [IntPtr]::Zero) { throw 'Setting folder timed out' }
 [FileDialogCheck]::PostMessage($dialog, 0x111, [IntPtr]1, [IntPtr]::Zero) | Out-Null
 $root = [System.Windows.Automation.AutomationElement]::FromHandle($dialog)
 $types = [System.Windows.Automation.OrCondition]::new(
  [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem),
  [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::DataItem))
 $firstItem = $true
 foreach ($name in $names) {
  $condition = [System.Windows.Automation.AndCondition]::new($types,
   [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $name))
  $deadline = (Get-Date).AddSeconds(5)
  do {
   Start-Sleep -Milliseconds 100
   $item = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
  } while ($null -eq $item -and (Get-Date) -lt $deadline)
  if ($null -eq $item) { throw "No folder list item: $name" }
  $pattern = $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
  if ($firstItem) { $pattern.Select(); $firstItem = $false } else { $pattern.AddToSelection() }
 }
}

if ($Action -notin @('all', 'cancel', 'select', 'close', 'overwrite')) { throw 'Action must be all, cancel, select, close or overwrite' }
$actions = if ($Action -eq 'all') { @('cancel', 'select', 'overwrite', 'close') } else { @($Action) }
$modes = @('js-sync-open', 'js-async-open', 'js-sync-save', 'js-async-save',
           'js-async-multiple', 'rust-async-multiple', 'rust-sync-open',
           'rust-async-open', 'rust-sync-save', 'rust-async-save',
           'js-sync-folder', 'js-async-folder', 'js-async-folder-multiple',
           'rust-sync-folder', 'rust-async-folder', 'rust-async-folder-multiple')
$modes = @($modes | Where-Object { $_ -like $ModeFilter })
if ($modes.Count -eq 0) { throw 'ModeFilter matches no scenario' }
$out = Join-Path $PWD 'target/system-dialogs-verify'
New-Item -ItemType Directory -Force $out | Out-Null
$first = Join-Path $out ('space # ' + [char]0x0442 + '.txt')
$second = Join-Path $out 'second.txt'
'first' | Set-Content -LiteralPath $first
'second' | Set-Content -LiteralPath $second
$firstFolder = Join-Path $out ('folder space # ' + [char]0x0442)
$secondFolder = Join-Path $out 'second-folder'
New-Item -ItemType Directory -Force $firstFolder,$secondFolder | Out-Null

foreach ($step in $actions) {
 foreach ($mode in $modes) {
  if ($step -eq 'overwrite' -and $mode -notlike '*save*') { continue }
  $info = [System.Diagnostics.ProcessStartInfo]::new((Join-Path $PWD 'target/debug/system-dialogs.exe'))
  $info.Arguments = $mode
  $info.UseShellExecute = $false
  $info.CreateNoWindow = $true
  $info.RedirectStandardError = $true
  $info.RedirectStandardOutput = $true
  $app = [System.Diagnostics.Process]::Start($info)
  $errors = $app.StandardError.ReadToEndAsync()
  $output = $app.StandardOutput.ReadToEndAsync()
  try {
   $deadline = (Get-Date).AddSeconds(20)
   do {
    Start-Sleep -Milliseconds 100
    if ($app.HasExited) { throw 'App exited before showing a dialog' }
    $dialog = [FileDialogCheck]::Dialog($app.Id)
   } while ($dialog -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline)
   if ($dialog -eq [IntPtr]::Zero) { throw 'No native file dialog' }
   $owner = [FileDialogCheck]::GetWindow($dialog, 4)
   [uint32]$ownerPid = 0
   [FileDialogCheck]::GetWindowThreadProcessId($owner, [ref]$ownerPid) | Out-Null
   if ($ownerPid -ne $app.Id -or [FileDialogCheck]::IsWindowEnabled($owner)) { throw 'Invalid owner or owner not disabled' }
   Start-Sleep -Milliseconds 500
   if ($Snapshots) {
    $rect = [FileDialogCheck+Rect]::new()
    [FileDialogCheck]::GetWindowRect($dialog, [ref]$rect) | Out-Null
    $bitmap = [System.Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $dc = $graphics.GetHdc()
    try {
     if (-not [FileDialogCheck]::PrintWindow($dialog, $dc, 2)) { throw 'Native picker snapshot failed' }
    } finally { $graphics.ReleaseHdc($dc); $graphics.Dispose() }
    try {
     $shots = Join-Path $PWD 'target/shots'
     New-Item -ItemType Directory -Force $shots | Out-Null
     $bitmap.Save((Join-Path $shots "folder-$step-$mode.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    } finally { $bitmap.Dispose() }
   }
   $destination = Join-Path $out ('new-' + $mode)
   [IntPtr]$answer = [IntPtr]::Zero
   if ($step -in @('select', 'overwrite')) {
    if ($mode -like '*folder*multiple*') {
     Select-FolderItems $dialog $out @([System.IO.Path]::GetFileName($firstFolder), [System.IO.Path]::GetFileName($secondFolder))
    } else {
    $edit = [FileDialogCheck]::Filename($dialog)
    if ($edit -eq [IntPtr]::Zero) { throw 'No filename control' }
    $name = $first
    if ($mode -like '*multiple*') { $name = '"' + $first + '" "' + $second + '"' }
    if ($mode -like '*folder*') {
     $name = $firstFolder
     if ($mode -like '*multiple*') { $name = '"' + $firstFolder + '" "' + $secondFolder + '"' }
    }
    if ($mode -like '*save*' -and $step -eq 'select') { $name = $destination }
    if ([FileDialogCheck]::SendText($edit, 0xC, [IntPtr]::Zero, $name, 2, 3000, [ref]$answer) -eq [IntPtr]::Zero) { throw 'Setting filename timed out' }
    }
    [FileDialogCheck]::PostMessage($dialog, 0x111, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    if ($mode -like '*folder*' -and $mode -notlike '*multiple*' -and $step -eq 'select' -and -not $app.WaitForExit(1000)) {
     # Entering a folder path can navigate first. Confirm the resulting folder.
     $edit = [FileDialogCheck]::Filename($dialog)
     [FileDialogCheck]::SendText($edit, 0xC, [IntPtr]::Zero, '', 2, 3000, [ref]$answer) | Out-Null
     [FileDialogCheck]::PostMessage($dialog, 0x111, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    }
    if ($step -eq 'overwrite') {
     $deadline = (Get-Date).AddSeconds(5)
     do {
      Start-Sleep -Milliseconds 100
      $prompt = [FileDialogCheck]::Prompt($app.Id, $dialog)
     } while ($prompt -eq [IntPtr]::Zero -and (Get-Date) -lt $deadline)
     if ($prompt -eq [IntPtr]::Zero) { throw 'No native overwrite confirmation' }
     Start-Sleep -Milliseconds 700
     # TDM_CLICK_BUTTON with IDNO: the confirmation uses native DirectUI.
     if ([FileDialogCheck]::SendValue($prompt, 0x466, [IntPtr]7, [IntPtr]::Zero, 2, 3000, [ref]$answer) -eq [IntPtr]::Zero) { throw 'Declining overwrite timed out' }
     Start-Sleep -Milliseconds 500
     [FileDialogCheck]::PostMessage($dialog, 0x111, [IntPtr]2, [IntPtr]::Zero) | Out-Null
    }
   } elseif ($step -eq 'close') {
    if ([FileDialogCheck]::SendValue($owner, 0x10, [IntPtr]::Zero, [IntPtr]::Zero, 2, 3000, [ref]$answer) -eq [IntPtr]::Zero) { throw 'Owner close timed out' }
   } else {
    [FileDialogCheck]::PostMessage($dialog, 0x111, [IntPtr]2, [IntPtr]::Zero) | Out-Null
   }
   if (-not $app.WaitForExit(7000)) { throw 'App did not complete the native operation' }
  } finally {
   if (-not $app.HasExited) { $app.Kill(); $app.WaitForExit() }
   $err = $errors.GetAwaiter().GetResult()
   $stdout = $output.GetAwaiter().GetResult()
   ($err + $stdout) | Set-Content (Join-Path $out "$step-$mode.log")
  }
  if ($app.ExitCode -ne 0) { throw "App exit $($app.ExitCode): $err" }
  if ($err -match '\[rwg/[^\]]+/(error|warn)\]|panicked') { throw "Diagnostics: $err" }
  if ($step -eq 'select') {
   if ($err -notmatch 'DIALOG (js result .*file:|rust result Ok\(Some)') { throw "Wrong selection: $err" }
   if ($mode -like '*folder*') {
    if ($err -notmatch 'folder') { throw 'Folder selection missing' }
    if ($mode -like '*multiple*' -and $err -notmatch 'second-folder') { throw 'Multiple folder selection lost a path' }
    if ($mode -like 'js*' -and $err -notmatch 'folder%20space%20%23%20%D1%82/') { throw 'Folder URL encoding or trailing slash incorrect' }
   } elseif ($mode -like '*multiple*' -and $err -notmatch 'second.txt') { throw 'Multiple selection lost a path' }
   if ($mode -like '*save*') {
    if ($err -notmatch ('new-' + $mode + '\.txt')) { throw 'Default extension missing' }
    if (Test-Path -LiteralPath ($destination + '.txt')) { throw 'Dialog wrote a file' }
   } elseif ($mode -notlike '*folder*' -and $mode -like 'js*' -and $err -notmatch 'space%20%23%20%D1%82.txt') { throw 'File URL encoding incorrect' }
  } elseif ($step -in @('cancel', 'overwrite')) {
   if ($err -notmatch 'DIALOG (js result null|rust result Ok\(None\))') { throw 'Cancel is not None/null' }
   if ((Get-Content -LiteralPath $first -Raw).Trim() -ne 'first') { throw 'Fixture was modified' }
  } elseif ($mode -like 'rust*' -and $err -notmatch 'DIALOG rust result Err\(Aborted\)') { throw 'Owner close did not abort Rust completion' }
  "PASS $step $mode"
 }
}
