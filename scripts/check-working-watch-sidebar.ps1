param(
 [Parameter(Mandatory=$true)][long]$WindowHandle,
 [Parameter(Mandatory=$true)][int]$WindowProcessId,
 [Parameter(Mandatory=$true)][string]$ExpectedSessionTitle,
 [Parameter(Mandatory=$true)][string]$Output
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if(Test-Path -LiteralPath $Output){throw 'Use a new evidence directory'}
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class WorkingWatchWindow {
 [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr handle);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr handle,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr handle,out Rect rect);
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr handle,IntPtr target,uint flags);
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
 public struct Rect {public int Left,Top,Right,Bottom;}
}
'@
[void][WorkingWatchWindow]::SetProcessDpiAwarenessContext([IntPtr](-4))
$handle=[IntPtr]$WindowHandle
[uint32]$owner=0
[void][WorkingWatchWindow]::GetWindowThreadProcessId($handle,[ref]$owner)
$process=Get-Process -Id $WindowProcessId
$title=[Text.StringBuilder]::new(1024)
[void][WorkingWatchWindow]::GetWindowText($handle,$title,$title.Capacity)
if(-not [WorkingWatchWindow]::IsWindow($handle) -or -not [WorkingWatchWindow]::IsWindowVisible($handle) -or
 $owner -ne $WindowProcessId -or $process.ProcessName -ne 'WindowsTerminal' -or
 -not $title.ToString().StartsWith('OC |') -or -not $title.ToString().Contains($ExpectedSessionTitle)){
 throw 'Exact visible OpenCode terminal not confirmed; no fallback or input'
}
$bounds=[WorkingWatchWindow+Rect]::new()
if(-not [WorkingWatchWindow]::GetWindowRect($handle,[ref]$bounds)){throw 'Window bounds unavailable'}
[void][IO.Directory]::CreateDirectory($Output)
$observations=@()
$unsupportedRanges=0
$accessibilityComplete=$true
try{
$root=[Windows.Automation.AutomationElement]::FromHandle($handle)
$elements=$root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
foreach($element in $elements){
 $pattern=$null
 if(-not $element.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){continue}
 foreach($label in @('Уведомлять о завершении','AInbox ·','Context','Todo')){
  $remaining=$pattern.DocumentRange.Clone()
  for($i=0;$i -lt 40;$i++){
   try{$range=$remaining.FindText($label,$false,$false)}catch{$unsupportedRanges++;break}
   if(-not $range){break}
   foreach($rectangle in $range.GetBoundingRectangles()){
    if($rectangle.X -ge $bounds.Left+0.70*($bounds.Right-$bounds.Left)){
     $observations+=@{label=$label;x=$rectangle.X;y=$rectangle.Y;width=$rectangle.Width;height=$rectangle.Height}
    }
   }
   $remaining.MoveEndpointByRange([System.Windows.Automation.Text.TextPatternRangeEndpoint]::Start,$range,[System.Windows.Automation.Text.TextPatternRangeEndpoint]::End)
  }
 }
}
}catch{$accessibilityComplete=$false}
$bitmap=[Drawing.Bitmap]::new(($bounds.Right-$bounds.Left),($bounds.Bottom-$bounds.Top))
$graphics=[Drawing.Graphics]::FromImage($bitmap)
$captured=$false
try{
 $dc=$graphics.GetHdc()
 try{$captured=[WorkingWatchWindow]::PrintWindow($handle,$dc,2)}finally{$graphics.ReleaseHdc($dc)}
 if($captured){
  $afterTitle=[Text.StringBuilder]::new(1024)
  [void][WorkingWatchWindow]::GetWindowText($handle,$afterTitle,$afterTitle.Capacity)
  if($afterTitle.ToString() -cne $title.ToString()){throw 'Active session changed during capture; screenshot not saved'}
  $left=[int]($bitmap.Width*0.70)
  $crop=$bitmap.Clone([Drawing.Rectangle]::new($left,0,$bitmap.Width-$left,$bitmap.Height),$bitmap.PixelFormat)
  try{$crop.Save((Join-Path $Output 'sidebar.png'),[Drawing.Imaging.ImageFormat]::Png)}finally{$crop.Dispose()}
 }
}finally{$graphics.Dispose();$bitmap.Dispose()}
$result=@{status='observed';windowHandle=$WindowHandle;windowProcessId=$WindowProcessId;inputEvents=0;focusChanged=$false;
 sidebarMatches=$observations;accessibilityComplete=$accessibilityComplete;unsupportedTextRanges=$unsupportedRanges;printWindowSucceeded=$captured;
 checkboxAccessible=if($accessibilityComplete -and $unsupportedRanges -eq 0){@($observations|Where-Object label -eq 'Уведомлять о завершении').Count -gt 0}else{$null}}
$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $Output 'receipt.json')
$result|ConvertTo-Json -Depth 6
