# Fills the system "save" dialog the app opens (render audio, export...) by
# typing a full path and pressing Enter. Waits for a dialog whose title is -Title.
#
#   powershell -File os-save-path.ps1 -Title "Renderizar audio" -Path C:\out\join.wav
#
# Only the keyboard is used (no mouse), and only while the dialog is focused.
param(
  [Parameter(Mandatory = $true)][string]$Title,
  [Parameter(Mandatory = $true)][string]$Path,
  [int]$TimeoutSeconds = 120
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class LtSave { [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h); }
"@
$root = [System.Windows.Automation.AutomationElement]::RootElement
$cond = New-Object System.Windows.Automation.PropertyCondition(
  [System.Windows.Automation.AutomationElement]::NameProperty, $Title)
$dlg = $null
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
while (-not $dlg -and (Get-Date) -lt $deadline) {
  Start-Sleep -Milliseconds 200
  $dlg = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond)
}
if (-not $dlg) { throw "the '$Title' dialog did not open" }
[LtSave]::SetForegroundWindow([IntPtr]$dlg.Current.NativeWindowHandle) | Out-Null
Start-Sleep -Milliseconds 1200
[System.Windows.Forms.SendKeys]::SendWait("^a"); Start-Sleep -Milliseconds 200
# SendKeys needs its special characters escaped.
$escaped = ($Path.ToCharArray() | ForEach-Object { $k = [string]$_; if ("+^%~(){}[]".Contains($k)) { "{" + $k + "}" } else { $k } }) -join ""
[System.Windows.Forms.SendKeys]::SendWait($escaped)
Start-Sleep -Milliseconds 500
[System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
Write-Output "saved to $Path"
