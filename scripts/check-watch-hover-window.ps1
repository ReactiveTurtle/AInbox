param([string]$LaunchScript,[string]$Directory,[Parameter(Mandatory=$true)][string]$Title,[Parameter(Mandatory=$true)][string]$Output,[switch]$Close,[switch]$ManualFocus,[switch]$ObserveOnly,[switch]$ReadOnly,[switch]$CompletionPopups,[string]$ExpectedStatusPattern)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class HoverWindow {
 public delegate bool Each(IntPtr handle,IntPtr extra);
 [DllImport("user32.dll")] public static extern bool EnumWindows(Each callback,IntPtr extra);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr handle,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
 [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr handle);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr handle);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr handle,out Rect rect);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
  [DllImport("user32.dll",SetLastError=true)] public static extern uint SendInput(uint count,Input[] inputs,int size);
  [StructLayout(LayoutKind.Sequential)] public struct Input {public uint type;public InputData data;}
  [StructLayout(LayoutKind.Explicit)] public struct InputData {
   [FieldOffset(0)] public MouseInput mouse;
   [FieldOffset(0)] public KeyInput key;
  }
  [StructLayout(LayoutKind.Sequential)] public struct MouseInput {public int x,y;public uint data,flags,time;public UIntPtr extra;}
  [StructLayout(LayoutKind.Sequential)] public struct KeyInput {public ushort key,scan;public uint flags,time;public UIntPtr extra;}
  public static bool PressKey(ushort key) {
   var down=new Input{type=1};down.data.key.key=key;down.data.key.flags=(key==0x26||key==0x28)?1u:0u;
   var up=down;up.data.key.flags|=2;
   return SendInput(2,new[]{down,up},Marshal.SizeOf<Input>())==2;
  }
 [DllImport("user32.dll")] public static extern bool GetCursorPos(out Point point);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr handle,uint message,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr handle,IntPtr target,uint flags);
 public struct Rect {public int Left,Top,Right,Bottom;}
 public struct Point {public int X,Y;}
}
'@
[void][HoverWindow]::SetProcessDpiAwarenessContext([IntPtr](-4))
function Find-Window {
 $script:found=[IntPtr]::Zero
 $callback=[HoverWindow+Each]{param($handle,$extra)
  $text=[Text.StringBuilder]::new(1024)
  [void][HoverWindow]::GetWindowText($handle,$text,$text.Capacity)
  if([HoverWindow]::IsWindowVisible($handle) -and $text.ToString().Contains($Title)){$script:found=$handle;return $false}
  return $true
 }
 [void][HoverWindow]::EnumWindows($callback,[IntPtr]::Zero)
 return $script:found
}
$ownership=Join-Path $Output 'window-owner.json'
if($Close){
 if(-not (Test-Path $ownership)){return}
 $saved=Get-Content $ownership -Raw|ConvertFrom-Json
 $handle=Find-Window
 if($handle -ne [IntPtr]::Zero){
  if($handle.ToInt64() -ne $saved.handle){throw 'Owned HWND mismatch; no close'}
  [void][HoverWindow]::PostMessage($handle,0x10,[IntPtr]::Zero,[IntPtr]::Zero)
 }
 return
}
if(Test-Path $ownership){throw 'Owned window receipt exists'}
$args='-w "'+$Title+'" --maximized new-tab --title "'+$Title+'" --suppressApplicationTitle -d "'+$Directory+'" "'+(Get-Command pwsh).Source+'" -NoProfile -File "'+$LaunchScript+'"'
$launcher=Start-Process -FilePath (Get-Command wt.exe).Source -ArgumentList $args -PassThru
$handle=[IntPtr]::Zero
$end=[datetime]::UtcNow.AddSeconds(15)
do{$handle=Find-Window;if($handle -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100}while([datetime]::UtcNow -lt $end)
if($handle -eq [IntPtr]::Zero){throw 'Unique terminal not found; no fallback'}
@{title=$Title;handle=$handle.ToInt64();launcherPid=$launcher.Id}|ConvertTo-Json|Set-Content $ownership
if(-not $ManualFocus -and -not $ObserveOnly -and -not $ReadOnly){[void][HoverWindow]::SetForegroundWindow($handle)}
function Demand-Focus {if([HoverWindow]::GetForegroundWindow() -ne $handle){throw 'Own window not foreground; input/capture refused'}}
$window=[HoverWindow+Rect]::new()
if(-not [HoverWindow]::GetWindowRect($handle,[ref]$window)){throw 'Window bounds unavailable'}
function Capture([string]$name){
 if(-not $ObserveOnly -and $name -in @('normal','hover','leave')){Demand-Focus}
 $bitmap=[Drawing.Bitmap]::new(($window.Right-$window.Left),($window.Bottom-$window.Top))
 $g=[Drawing.Graphics]::FromImage($bitmap)
 try{
  if([HoverWindow]::GetForegroundWindow() -eq $handle){$g.CopyFromScreen($window.Left,$window.Top,0,0,$bitmap.Size)}
  else{$dc=$g.GetHdc();try{if(-not [HoverWindow]::PrintWindow($handle,$dc,2)){throw 'Owned window capture unavailable'}}finally{$g.ReleaseHdc($dc)}}
  $bitmap.Save((Join-Path $Output ($name+'.png')),[Drawing.Imaging.ImageFormat]::Png)
  $events=Join-Path $Output 'hover-events.json'
  if(Test-Path $events){Copy-Item -LiteralPath $events -Destination (Join-Path $Output ('trace-'+$name+'.json'))}
 }finally{$g.Dispose();$bitmap.Dispose()}
}
$script:automationError=$null
$script:accessibleText=''
function Label-Rectangle([string]$labelText='Итоги: эта сессия') {
 $element=[Windows.Automation.AutomationElement]::FromHandle($handle)
 $all=$element.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
 foreach($item in $all){
  $pattern=$null
  if($item.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){
   try{
    $text=$pattern.DocumentRange.GetText(-1)
    if($text.Length -gt $script:accessibleText.Length){$script:accessibleText=$text}
     if(-not $text.Contains($labelText)){continue}
     $range=$pattern.DocumentRange.FindText($labelText,$false,$false)
    if($range){$rects=$range.GetBoundingRectangles();if($rects.Count -gt 0){return $rects[0]}}
   }catch{$script:automationError=$_.Exception.Message}
  }
 }
 return $null
}
$label=$null
$end=[datetime]::UtcNow.AddSeconds(30)
do{try{$label=Label-Rectangle}catch{$script:automationError=$_.Exception.Message};if($label){break};Start-Sleep -Milliseconds 150}while([datetime]::UtcNow -lt $end)
if(-not $label){
 @{automationError=$script:automationError;accessibleText=$script:accessibleText}|ConvertTo-Json|Set-Content (Join-Path $Output 'automation-diagnostic.json')
 Capture 'missing-control'
 throw 'Exact checkbox accessible range not found; no pointer input'
}
function Move-Pointer([int]$x,[int]$y){
 if(-not $ManualFocus){
  $shell=New-Object -ComObject WScript.Shell
  [void]$shell.AppActivate($Title)
  [void][HoverWindow]::SetForegroundWindow($handle)
  Start-Sleep -Milliseconds 200
 }
 Demand-Focus
  if(-not [HoverWindow]::SetCursorPos($x,$y)){throw 'Windows refused moving pointer; no hover claim'}
 $point=[HoverWindow+Point]::new()
 if(-not [HoverWindow]::GetCursorPos([ref]$point) -or $point.X -ne $x -or $point.Y -ne $y){throw 'Pointer position was not confirmed'}
 Start-Sleep -Milliseconds 600
}
function Measure-Hover {
 $a=[Drawing.Bitmap]::new((Join-Path $Output 'normal.png'))
 $b=[Drawing.Bitmap]::new((Join-Path $Output 'hover.png'))
 $c=[Drawing.Bitmap]::new((Join-Path $Output 'leave.png'))
 try{
  $changed=0;$after=0
  $left=[Math]::Max(0,[int]($label.X-$window.Left));$top=[Math]::Max(0,[int]($label.Y-$window.Top))
  $right=[Math]::Min($a.Width,$left+[int]$label.Width);$bottom=[Math]::Min($a.Height,$top+[int]$label.Height)
  for($y=$top;$y -lt $bottom;$y++){for($x=$left;$x -lt $right;$x++){
   if($a.GetPixel($x,$y).ToArgb() -ne $b.GetPixel($x,$y).ToArgb()){$changed++}
   if($a.GetPixel($x,$y).ToArgb() -ne $c.GetPixel($x,$y).ToArgb()){$after++}
  }}
  return @{status=if($changed -gt 20 -and $after -eq 0){'passed'}else{'failed'};changedHoverPixels=$changed;changedAfterLeavePixels=$after}
 }finally{$a.Dispose();$b.Dispose();$c.Dispose()}
}
$confirmedStatus=$null
if($ReadOnly -and $ExpectedStatusPattern){
 $end=[datetime]::UtcNow.AddSeconds(15)
 do{
  $element=[Windows.Automation.AutomationElement]::FromHandle($handle)
  foreach($item in $element.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
   $pattern=$null
   if($item.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){
    $match=[regex]::Match($pattern.DocumentRange.GetText(-1),$ExpectedStatusPattern)
    if($match.Success){$confirmedStatus=$match.Value;break}
   }
  }
  if($confirmedStatus){break};Start-Sleep -Milliseconds 100
 }while([datetime]::UtcNow -lt $end)
 if(-not $confirmedStatus){Capture 'not-ready';throw 'Control rendered but expected confirmed status was not observed'}
}
Capture 'loaded'
if($CompletionPopups){
 $shell=New-Object -ComObject WScript.Shell
 if($ManualFocus){
  @{title=$Title;handle=$handle.ToInt64();status='waiting-for-owner-focus';expires=$null}|ConvertTo-Json|Set-Content (Join-Path $Output 'manual-focus-ready.json')
  while([HoverWindow]::GetForegroundWindow() -ne $handle){
   if(-not [HoverWindow]::IsWindow($handle)){throw 'Owner closed the test terminal; verification cancelled'}
   Start-Sleep -Milliseconds 100
  }
 }
 function Focus-OwnWindow {
  if($ManualFocus){Demand-Focus;return}
  if([HoverWindow]::GetForegroundWindow() -ne $handle){
   [void]$shell.AppActivate($Title)
   [void][HoverWindow]::SetForegroundWindow($handle)
   $until=[datetime]::UtcNow.AddSeconds(2)
   while([HoverWindow]::GetForegroundWindow() -ne $handle -and [datetime]::UtcNow -lt $until){Start-Sleep -Milliseconds 100}
  }
  Demand-Focus
 }
 Focus-OwnWindow
  function Await-Range([string]$text){
  $end=[datetime]::UtcNow.AddSeconds(12)
  do{$range=Label-Rectangle $text;if($range){return $range};Start-Sleep -Milliseconds 100}while([datetime]::UtcNow -lt $end)
   Capture 'missing-native-text'
   @{expected=$text;accessibleText=$script:accessibleText}|ConvertTo-Json|Set-Content (Join-Path $Output 'missing-native-text.json')
   throw "Expected native UI text missing: $text"
 }
  function Click-Range($range,[int]$holdMilliseconds=0){
   Focus-OwnWindow
   if(-not [HoverWindow]::SetCursorPos([int]($range.X+$range.Width/2),[int]($range.Y+$range.Height/2))){throw 'Windows refused moving pointer'}
   Start-Sleep -Milliseconds 100
   [HoverWindow]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
   try{if($holdMilliseconds){Start-Sleep -Milliseconds $holdMilliseconds;Capture 'button-held'}}
   finally{[HoverWindow]::mouse_event(4,0,0,0,[UIntPtr]::Zero)}
  }
  Click-Range (Await-Range 'Итоги: эта сессия') 1200
  [void](Await-Range 'Итоги выполнения — эта сессия')
 [void](Await-Range 'Наследовать')
 [void](Await-Range 'Не уведомлять')
 Capture 'session-popup'
 Focus-OwnWindow
 if(-not [HoverWindow]::PressKey(0x0d)){throw 'Windows refused Enter'}
 [void](Await-Range 'AInbox · Наследовать · включено')
  Click-Range (Await-Range 'Итоги: эта сессия') 1200
  [void](Await-Range 'Итоги выполнения — эта сессия')
  Focus-OwnWindow
  if(-not [HoverWindow]::PressKey(0x1b)){throw 'Windows refused Escape'}
  Start-Sleep -Milliseconds 300
  Click-Range (Await-Range 'Итоги: эта сессия')
  [void](Await-Range 'Итоги выполнения — эта сессия')
 Click-Range (Await-Range 'Уведомлять')
 [void](Await-Range 'Подтверждено сервером')
  Click-Range (Await-Range 'Итоги: все проекты') 1200
 $script:accessibleText=''
  [void](Await-Range 'Итоги выполнения — все проекты')
 if($script:accessibleText.Contains('Наследовать')){throw 'Session modes leaked into global popup'}
 Capture 'global-popup'
  Click-Range (Await-Range 'Не уведомлять')
  Start-Sleep -Milliseconds 400
  Capture 'popups-saved'
  Click-Range (Await-Range 'Итоги: эта сессия')
  [void](Await-Range 'Итоги выполнения — эта сессия')
  Focus-OwnWindow
  if(-not [HoverWindow]::PressKey(0x28)){throw 'Windows refused Down'}
  Start-Sleep -Milliseconds 200
  if(-not [HoverWindow]::PressKey(0x0d)){throw 'Windows refused Enter'}
  [void](Await-Range 'AInbox · Не уведомлять')
  Click-Range (Await-Range 'Итоги: все проекты')
  [void](Await-Range 'Итоги выполнения — все проекты')
  Focus-OwnWindow
  if(-not [HoverWindow]::PressKey(0x1b)){throw 'Windows refused Escape'}
  Start-Sleep -Milliseconds 300
  Click-Range (Await-Range 'Итоги: все проекты')
  [void](Await-Range 'Итоги выполнения — все проекты')
  Focus-OwnWindow
  if(-not [HoverWindow]::PressKey(0x26)){throw 'Windows refused Up'}
  Start-Sleep -Milliseconds 200
  if(-not [HoverWindow]::PressKey(0x0d)){throw 'Windows refused Enter'}
  [void](Await-Range 'Итоги: все проекты · [x]')
  Capture 'keyboard-saved'
  @{status='passed';sessionPopup=$true;globalPopup=$true;heldReleaseMilliseconds=1200;sessionSelection='mouse+keyboard';globalSelection='mouse+keyboard';currentModeEnter='no-op';escape='both scopes';maximized=$true;hoverVerified=$false;paletteOpeningVerified=$false;manualFocus=$ManualFocus.IsPresent}|ConvertTo-Json -Depth 4|Set-Content (Join-Path $Output 'window-receipt.json')
  return
}
if($ReadOnly){
  @{status='passed';renderedControl=$true;confirmedStatus=$confirmedStatus;maximized=$true;mouseClicks=0;programmaticPointerMoves=0;readOnly=$true}|ConvertTo-Json|Set-Content (Join-Path $Output 'window-receipt.json')
 return
}
if($ObserveOnly){
 @{status='waiting-for-owner-hover';title=$Title;expires=$null;programmaticPointerMoves=0;finish='hover label, move away, then close this owned window'}|ConvertTo-Json|Set-Content (Join-Path $Output 'manual-hover-ready.json')
 $seenNormal=$false;$seenHover=$false;$seenLeave=$false
 while([HoverWindow]::IsWindow($handle)){
  $events=$null
  try{$events=Get-Content (Join-Path $Output 'hover-events.json') -Raw -ErrorAction Stop|ConvertFrom-Json}catch{}
  if($events -and $events.status -eq 'ready' -and $events.interactive){
   if(-not $seenNormal -and -not $events.highlighted){Capture 'normal';$seenNormal=$true}
   if($seenNormal -and -not $seenHover -and $events.highlighted -and $events.observed.over -gt 0){
    Start-Sleep -Milliseconds 150
    Capture 'hover';$seenHover=$true
   }
   if($seenHover -and -not $seenLeave -and -not $events.highlighted -and $events.observed.out -gt 0){
    Start-Sleep -Milliseconds 150
    Capture 'leave';$seenLeave=$true
   }
  }
  Start-Sleep -Milliseconds 100
 }
 if(-not ($seenNormal -and $seenHover -and $seenLeave)){throw 'Window closed without full hover/leave evidence; no automatic input was sent'}
}else{
if($ManualFocus){
 @{title=$Title;handle=$handle.ToInt64();status='waiting-for-owner-focus';expires=$null;cancel='close the owned terminal window'}|ConvertTo-Json|Set-Content (Join-Path $Output 'manual-focus-ready.json')
 Write-Host "Click the title of $Title once; do not click the checkbox."
 while([HoverWindow]::GetForegroundWindow() -ne $handle){
  if(-not [HoverWindow]::IsWindow($handle)){throw 'Owner closed the test terminal; verification cancelled'}
  Start-Sleep -Milliseconds 150
 }
 Demand-Focus
 if(-not [HoverWindow]::GetWindowRect($handle,[ref]$window)){throw 'Owned window bounds unavailable after activation'}
 $label=Label-Rectangle
 if(-not $label){throw 'Checkbox range unavailable after activation'}
}
$outsideX=$window.Left+80;$outsideY=$window.Top+100
Move-Pointer $outsideX $outsideY
Start-Sleep -Seconds 2
Capture 'normal'
Move-Pointer ([int]($label.X+$label.Width/2)) ([int]($label.Y+$label.Height/2))
Capture 'hover'
Move-Pointer $outsideX $outsideY
Capture 'leave'
}
$hover=Measure-Hover
@{status=$hover.status;changedHoverPixels=$hover.changedHoverPixels;changedAfterLeavePixels=$hover.changedAfterLeavePixels;maximized=$true;realMouseMovement=$true;mouseClicks=0;observeOnly=$ObserveOnly.IsPresent;programmaticPointerMoves=if($ObserveOnly){0}else{3};manualWindowActivation=$ManualFocus.IsPresent;window=@{left=$window.Left;top=$window.Top;right=$window.Right;bottom=$window.Bottom};label=@{x=$label.X;y=$label.Y;width=$label.Width;height=$label.Height}}|ConvertTo-Json -Depth 4|Set-Content (Join-Path $Output 'window-receipt.json')
if($hover.status -ne 'passed'){throw 'Hover did not change/restore the label pixels'}
