param([Parameter(Mandatory=$true)][string]$Output,[string]$SessionLabel='Завершения сессии',[string]$GlobalLabel='Завершения OpenCode')
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Output=[IO.Path]::GetFullPath($Output)
if(-not $Output.StartsWith((Join-Path $root 'artifacts/completion-controls-update')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only task evidence output accepted'}
if(Test-Path -LiteralPath $Output){throw 'Refuse replacing an existing observation'}
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$targets=@(Get-Process -Name WindowsTerminal,opencode -ErrorAction SilentlyContinue|Select-Object -ExpandProperty Id)
$windows=@()
function Visible-RightLabel($range,[string]$text,$bounds){
 $found=$range.FindText($text,$false,$false)
 if(-not $found){return $false}
 foreach($rect in $found.GetBoundingRectangles()){
  if($rect.Width -gt 0 -and $rect.X -ge ($bounds.X+$bounds.Width*0.65) -and $rect.Y -ge $bounds.Y -and $rect.Y -lt ($bounds.Y+350)){return $true}
 }
 return $false
}
foreach($window in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children,[Windows.Automation.Condition]::TrueCondition)){
 $part='window-properties';$windowProcess=$null
 try{
  $current=$window.Current
  if($current.ProcessId -notin $targets -or $current.IsOffscreen){continue}
  $windowProcess=$current.ProcessId;$part='text-patterns'
  $bounds=$current.BoundingRectangle
  $newSession=$false;$newGlobal=$false;$old=$false;$textAvailable=$false;$unsupportedPatterns=0
  foreach($element in $window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
   $pattern=$null
   if(-not $element.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){continue}
   $textAvailable=$true;$range=$pattern.DocumentRange
   $part='label-ranges'
   try{
     if(Visible-RightLabel $range $SessionLabel $bounds){$newSession=$true}
     if(Visible-RightLabel $range $GlobalLabel $bounds){$newGlobal=$true}
    if(Visible-RightLabel $range 'Уведомлять о завершении' $bounds){$old=$true}
   }catch{$unsupportedPatterns++}
  }
  $windows+=@{handle=$current.NativeWindowHandle;processId=$current.ProcessId;newSessionControl=$newSession;newGlobalControl=$newGlobal;oldControl=$old;textAvailable=$textAvailable;unsupportedPatterns=$unsupportedPatterns}
 }catch{$windows+=@{processId=$windowProcess;observation='unavailable';part=$part;errorType=$_.Exception.GetType().FullName;errorId=$_.FullyQualifiedErrorId;privateDiagnosticsRedacted=$true}}
}
$result=[ordered]@{status='read-only-observation';windows=$windows;visibleNewControls=@($windows|Where-Object {$_.newSessionControl -and $_.newGlobalControl}).Count;visibleOldControls=@($windows|Where-Object {$_.oldControl -and -not $_.newGlobalControl}).Count;unconfirmedWindows=@($windows|Where-Object {-not ($_.newSessionControl -and $_.newGlobalControl)}).Count;focusChanges=0;keyboardInput=0;mouseInput=0;clientReloadCalls=0;hiddenTabsVerified=$false;allClientsVerified=$false}
$result|ConvertTo-Json -Depth 6|Set-Content -LiteralPath $Output
$result|ConvertTo-Json -Depth 6
