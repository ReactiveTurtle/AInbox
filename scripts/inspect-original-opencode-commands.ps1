param([Parameter(Mandatory=$true)][long]$WindowHandle,[Parameter(Mandatory=$true)][int]$WindowProcessId,
 [Parameter(Mandatory=$true)][string]$ExpectedSessionTitle,[Parameter(Mandatory=$true)][string]$Output,
 [ValidateSet('OpenPalette','FilterReload','FilterPlugins','FilterExit','OpenPlugins','FilterAInboxTui','ToggleAInboxTui','ClosePlugins','ToggleSidebar')][string]$Action='OpenPalette',
 [ValidateSet('','reload','plugins')][string]$ExpectedFilter='',
 [ValidateSet('disable','enable')][string]$ExpectedPluginAction='disable')
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if(Test-Path -LiteralPath $Output){throw 'Use new evidence directory; do not repeat keys blindly'}
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class OriginalCommandWindow {
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr handle,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr handle,out Rect rect);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr handle);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr handle,IntPtr target,uint flags);
 [DllImport("user32.dll")] public static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
 public struct Rect {public int Left,Top,Right,Bottom;}
}
'@
[void][OriginalCommandWindow]::SetProcessDpiAwarenessContext([IntPtr](-4))
$handle=[IntPtr]$WindowHandle
[uint32]$owner=0
[void][OriginalCommandWindow]::GetWindowThreadProcessId($handle,[ref]$owner)
$title=[Text.StringBuilder]::new(1024)
[void][OriginalCommandWindow]::GetWindowText($handle,$title,$title.Capacity)
if($owner -ne $WindowProcessId -or (Get-Process -Id $WindowProcessId).ProcessName -ne 'WindowsTerminal' -or
 -not [OriginalCommandWindow]::IsWindowVisible($handle) -or -not $title.ToString().Contains($ExpectedSessionTitle)){
 throw 'Exact original session window not confirmed; no keyboard input'
}
[void][IO.Directory]::CreateDirectory($Output)
if([OriginalCommandWindow]::GetForegroundWindow() -ne $handle){
 $activation=New-Object -ComObject WScript.Shell
 [void]$activation.AppActivate($WindowProcessId)
 [void][OriginalCommandWindow]::SetForegroundWindow($handle)
 Start-Sleep -Milliseconds 200
}
if([OriginalCommandWindow]::GetForegroundWindow() -ne $handle){throw 'Exact window not foreground; no keyboard input'}
@{status='ui-action-intent';action=$Action;handle=$WindowHandle;process=$WindowProcessId;serverReloadCalls=0}|ConvertTo-Json|Set-Content (Join-Path $Output 'receipt.json')
if($Action -in @('OpenPalette','ToggleSidebar')){
 $key=if($Action -eq 'OpenPalette'){0x50}else{0x58}
 [OriginalCommandWindow]::keybd_event(0x11,0,0,[UIntPtr]::Zero)
 try{[OriginalCommandWindow]::keybd_event($key,0,0,[UIntPtr]::Zero);[OriginalCommandWindow]::keybd_event($key,0,2,[UIntPtr]::Zero)}
 finally{[OriginalCommandWindow]::keybd_event(0x11,0,2,[UIntPtr]::Zero)}
 if($Action -eq 'ToggleSidebar'){
  Start-Sleep -Milliseconds 100
  $keys=New-Object -ComObject WScript.Shell
  $keys.SendKeys('b')
 }
}else{
 $element=[Windows.Automation.AutomationElement]::FromHandle($handle)
 $confirmed=$false
 foreach($item in $element.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
  $pattern=$null
  if($item.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){
   try{
    $text=$pattern.DocumentRange.GetText(-1)
    if($Action -in @('FilterAInboxTui','ToggleAInboxTui','ClosePlugins')){
     if($text.Contains('Plugins') -and $text.Contains('ainbox.tui') -and $text.Contains('TUI')){$confirmed=$true;break}
    }elseif($text.Contains('Commands') -and $text.Contains($(if($ExpectedFilter){$ExpectedFilter}else{'Search'}))){$confirmed=$true;break}
   }catch{}
  }
 }
 if(-not $confirmed){throw 'Expected command palette not confirmed; no text input sent'}
 $keys=New-Object -ComObject WScript.Shell
 if($Action -eq 'FilterAInboxTui'){
  if(-not $text.Contains('Search')){throw 'Empty plugin search not confirmed'}
  $keys.SendKeys('ainbox.tui')
 }elseif($Action -eq 'ToggleAInboxTui'){
  if(-not $text.Contains($ExpectedPluginAction)){throw 'Expected TUI plugin action unavailable; no toggle'}
  $keys.SendKeys('{ENTER}')
 }elseif($Action -eq 'ClosePlugins'){
  $keys.SendKeys('{ESC}')
 }elseif($Action -eq 'OpenPlugins'){
  if($ExpectedFilter -cne 'plugins' -or -not $text.Contains('Plugins')){throw 'Plugins palette item not confirmed'}
  $keys.SendKeys('{ENTER}')
 }else{
  $filter=@{FilterReload='reload';FilterPlugins='plugins';FilterExit='exit'}[$Action]
  # OpenTUI Ctrl+A means line home, not select-all; Ctrl+K deletes to line end.
  if($ExpectedFilter){$keys.SendKeys('^a');$keys.SendKeys('^k')}
  $keys.SendKeys($filter)
 }
}
Start-Sleep -Milliseconds 400
$bounds=[OriginalCommandWindow+Rect]::new()
if(-not [OriginalCommandWindow]::GetWindowRect($handle,[ref]$bounds)){throw 'Window bounds unavailable'}
$bitmap=[Drawing.Bitmap]::new(($bounds.Right-$bounds.Left),($bounds.Bottom-$bounds.Top))
$graphics=[Drawing.Graphics]::FromImage($bitmap)
try{
 $dc=$graphics.GetHdc();try{$captured=[OriginalCommandWindow]::PrintWindow($handle,$dc,2)}finally{$graphics.ReleaseHdc($dc)}
 if(-not $captured){throw 'Palette capture unavailable; do not send further keys'}
 $crop=$bitmap.Clone([Drawing.Rectangle]::new([int]($bitmap.Width*0.2),0,[int]($bitmap.Width*0.6),$bitmap.Height),$bitmap.PixelFormat)
 try{$crop.Save((Join-Path $Output 'commands.png'),[Drawing.Imaging.ImageFormat]::Png)}finally{$crop.Dispose()}
}finally{$graphics.Dispose();$bitmap.Dispose()}
Write-Host "Command-palette observation: $Output"
