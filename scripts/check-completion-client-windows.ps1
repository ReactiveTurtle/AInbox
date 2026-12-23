param([Parameter(Mandatory=$true)][string]$Output)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if(Test-Path -LiteralPath $Output){throw 'Use a new evidence directory'}
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class CompletionClientWindow {
 public delegate bool Each(IntPtr handle,IntPtr extra);
 [DllImport("user32.dll")] public static extern bool EnumWindows(Each callback,IntPtr extra);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr handle,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr handle);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
}
'@
$script:windows=@()
$callback=[CompletionClientWindow+Each]{param($handle,$extra)
 if(-not [CompletionClientWindow]::IsWindowVisible($handle)){return $true}
 [uint32]$owner=0;[void][CompletionClientWindow]::GetWindowThreadProcessId($handle,[ref]$owner)
 $process=Get-Process -Id $owner -ErrorAction SilentlyContinue
 if($process.ProcessName -ne 'WindowsTerminal'){return $true}
 $caption=[Text.StringBuilder]::new(1024);[void][CompletionClientWindow]::GetWindowText($handle,$caption,$caption.Capacity)
 if($caption.ToString() -notmatch '(^OC\s*\||OpenCode)'){return $true}
 $record=[ordered]@{handle=$handle.ToInt64();pid=$owner;title=$caption.ToString();controlVisible=$false;newModeConfirmed=$false;statusText=$null;readable=$true}
 try {
  $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
  foreach($element in $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
   $pattern=$null
   if(-not $element.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern,[ref]$pattern)){continue}
   # Read accessibility in memory only. Persist no prompt, message or terminal body.
   $text=$pattern.DocumentRange.GetText(-1)
   if($text.Contains('Уведомлять о завершении')){$record.controlVisible=$true}
   $match=[regex]::Match($text,'AInbox\s*·\s*([^\r\n]{1,140})')
   if($match.Success){$record.statusText=$match.Groups[1].Value.Trim();$record.newModeConfirmed=($record.statusText -match '^(Наследовать|Уведомлять|Не уведомлять)')}
  }
 }catch{$record.readable=$false}
 $script:windows+=@([pscustomobject]$record)
 return $true
}
[void][CompletionClientWindow]::EnumWindows($callback,[IntPtr]::Zero)
[void][IO.Directory]::CreateDirectory($Output)
$result=@{status='observed';inputEvents=0;focusChanged=$false;windows=$script:windows;allObservedWindowsConfirmed=($script:windows.Count -gt 0 -and @($script:windows|Where-Object {-not $_.newModeConfirmed}).Count -eq 0);scope='visible WindowsTerminal captions OC/OpenCode only; hidden tabs and other hosts are not proven'}
$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $Output 'receipt.json')
$result|ConvertTo-Json -Depth 6
