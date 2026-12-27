$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type 'using System; using System.Runtime.InteropServices; public class TrayWindow { [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr hwnd,int cmd); }'
$owner=Get-Process -Id OWNER_ID
$window=$owner.MainWindowHandle
if (!$window) {exit 1}
$icon=New-Object System.Windows.Forms.NotifyIcon
$icon.Icon=[Drawing.Icon]::ExtractAssociatedIcon($owner.Path)
$icon.Text='Bell Scheduler - click to restore'
$icon.add_Click({[Windows.Forms.Application]::ExitThread()})
$timer=New-Object Windows.Forms.Timer
$timer.Interval=1000
$timer.add_Tick({if ($owner.HasExited){[Windows.Forms.Application]::ExitThread()}})
$timer.Start()
try {
 $icon.Visible=$true
 [TrayWindow]::ShowWindowAsync($window,0)
 [Windows.Forms.Application]::Run()
} finally {
 if (!$owner.HasExited){[TrayWindow]::ShowWindowAsync($window,9)}
 $icon.Dispose()
}
