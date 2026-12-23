param([Parameter(Mandatory=$true)][string]$VerificationEvidence,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$evidence=(Resolve-Path -LiteralPath $VerificationEvidence).Path
$allowed=Join-Path $root 'artifacts/telegram-setup-ui'
if(-not $evidence.StartsWith($allowed+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw 'Only Telegram setup verification evidence is accepted'}
$proof=Get-Content (Join-Path $evidence 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'passed' -or -not @($proof.phases|Where-Object {$_.name -eq 'browser' -and $_.exit -eq 0}).Count){throw 'Native Chrome verification must pass first'}
$assets=Join-Path $root 'web/dist/telegram-setup-verify/browser'
if($proof.assets -cne $assets -or -not $proof.assetHashes){throw 'Unexpected verified UI assets'}
foreach($input in $proof.inputHashes|Where-Object {$_.path -like 'web/*' -or $_.path -eq 'scripts/build-workspace-ui.cjs'}){
 if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw 'Verified UI input changed'}
}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app'
$ui=Join-Path $app 'ui'
$exe=Join-Path $app 'ainbox.exe'
$origin='http://127.0.0.1:5220'
foreach($path in @($ui,$assets)){
 for($p=[IO.Path]::GetFullPath($path);$p;$p=[IO.Path]::GetDirectoryName($p)){
  if((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'UI install refuses links/junctions'}
 }
}
$listener=Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen
$process=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listener.OwningProcess)
if($process.ExecutablePath -cne $exe){throw 'Expected existing per-user core process'}
$before=@{pid=$process.ProcessId;start=$process.CreationDate.ToUniversalTime().ToString('o');exeHash=(Get-FileHash $exe).Hash}
if((Invoke-RestMethod -Uri "$origin/health" -TimeoutSec 5).status -ne 'ok'){throw 'Working core is not healthy'}
$files=@(foreach($asset in $proof.assetHashes){
 $source=[IO.Path]::GetFullPath((Join-Path $assets $asset.path))
 if(-not $source.StartsWith($assets+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw 'Invalid asset path'}
 if((Get-FileHash -LiteralPath $source).Hash -ne $asset.sha256){throw 'Verified UI asset changed'}
 @{relative=$asset.path;source=$source;destination=(Join-Path $ui $asset.path);sha256=$asset.sha256}
})
$index=@($files|Where-Object relative -eq 'index.html')
if($index.Count -ne 1){throw 'Expected one verified index'}
foreach($asset in $files|Where-Object relative -ne 'index.html'){
 if((Test-Path -LiteralPath $asset.destination) -and (Get-FileHash -LiteralPath $asset.destination).Hash -ne $asset.sha256){throw 'An existing non-index asset differs; inspect before overwrite'}
}
$plan=@{ui=$ui;origin=$origin;assets=$assets;files=$files.Count;onlyStaticUi=$true;serviceRestarted=$false;databaseWrites=0;realTelegramCalls=0;grantsChanged=$false;applied=$false}
if(-not $Apply){$plan|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N')
$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/telegram-setup-ui-'+$id)
[void][IO.Directory]::CreateDirectory($backup)
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath $backup -AclObject $acl
Copy-Item -LiteralPath $ui -Destination (Join-Path $backup 'ui') -Recurse
$record=[ordered]@{status='backed-up';backup=$backup;processBefore=$before;onlyStaticUi=$true;serviceRestarted=$false;databaseWrites=0;realTelegramCalls=0;grantsChanged=$false}
$receipt=Join-Path $evidence ('installation-'+$id+'.json')
function Save{$record|ConvertTo-Json -Depth 7|Set-Content $receipt}
Save
$temporary=Join-Path $ui ('.index-'+$id+'.tmp')
try{
 foreach($asset in $files|Where-Object relative -ne 'index.html'){
  if(Test-Path -LiteralPath $asset.destination){continue}
  [void][IO.Directory]::CreateDirectory((Split-Path -Parent $asset.destination))
  [IO.File]::Copy($asset.source,$asset.destination,$false)
 }
 [IO.File]::Copy($index[0].source,$temporary,$false)
 [IO.File]::Replace($temporary,(Join-Path $ui 'index.html'),(Join-Path $backup 'previous-index.html'))
 $record.status='static-index-switched';Save
 $handler=[Net.Http.HttpClientHandler]::new();$handler.UseProxy=$false;$handler.AllowAutoRedirect=$false
 $client=[Net.Http.HttpClient]::new($handler);$client.Timeout=[TimeSpan]::FromSeconds(10)
 try{
  foreach($asset in $files){
   $encoded=($asset.relative.Replace('\','/').Split('/')|ForEach-Object {[Uri]::EscapeDataString($_)}) -join '/'
   $url=if($asset.relative -eq 'index.html'){"$origin/"}else{"$origin/ui-assets/$encoded"}
   $bytes=$client.GetByteArrayAsync($url).GetAwaiter().GetResult()
   $actual=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
   if($actual -ne $asset.sha256){throw 'Working HTTP asset differs from the verified UI'}
  }
 }finally{$client.Dispose();$handler.Dispose()}
 $afterProcess=Get-CimInstance Win32_Process -Filter ('ProcessId='+$before.pid)
 if(-not $afterProcess -or $afterProcess.ExecutablePath -cne $exe -or $afterProcess.CreationDate.ToUniversalTime().ToString('o') -cne $before.start -or (Get-FileHash $exe).Hash -ne $before.exeHash){throw 'Working core identity changed during static installation'}
 if((Invoke-RestMethod -Uri "$origin/health" -TimeoutSec 5).status -ne 'ok'){throw 'Post-install health failed'}
 $record.status='installed-static-ui-verified';$record.httpAssetHashesMatch=$true;$record.processUnchanged=$true;Save
}catch{$record.error=$_.Exception.Message;Save;throw}
finally{if(Test-Path -LiteralPath $temporary){[IO.File]::Delete($temporary)};Write-Host "Installation evidence: $receipt"}
