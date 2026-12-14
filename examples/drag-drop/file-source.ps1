param([Parameter(Mandatory=$true)][string]$FixtureDir)
# An independent .NET OLE source for xtask gui-smoke. It does not call rwg.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class SourceDpi {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][SourceDpi]::SetProcessDPIAware()
$form = New-Object System.Windows.Forms.Form
$form.Text = 'OLE file source (rwg verification)'
$form.StartPosition = 'Manual'
$form.Location = New-Object System.Drawing.Point(40,140)
$form.Size = New-Object System.Drawing.Size(360,190)
$form.AutoScaleMode = 'None'
$label = New-Object System.Windows.Forms.Label
$label.Dock = 'Fill'
$label.TextAlign = 'MiddleCenter'
$label.Text = "Drag these files to rwg`n(one.txt and a folder)"
$label.BackColor = [System.Drawing.Color]::LightSteelBlue
$list = New-Object System.Collections.Specialized.StringCollection
[void]$list.Add((Join-Path $FixtureDir 'one.txt'))
[void]$list.Add((Join-Path $FixtureDir 'folder'))
$data = New-Object System.Windows.Forms.DataObject
$data.SetFileDropList($list)
$label.Add_MouseDown({
    if ($_.Button -eq [System.Windows.Forms.MouseButtons]::Left) {
        $effect = $label.DoDragDrop($data, [System.Windows.Forms.DragDropEffects]::Copy)
        [Console]::WriteLine("SOURCE result $effect")
    }
})
$form.Controls.Add($label)
[void]$form.ShowDialog()
$form.Dispose()
