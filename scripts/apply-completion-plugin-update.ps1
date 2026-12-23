param([Parameter(Mandatory=$true)][string]$VerificationEvidence,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$proof=Get-Content (Join-Path $VerificationEvidence 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'verified-not-installed'){throw 'Verified plugin required'}
foreach($input in $proof.inputHashes){if((Get-FileHash (Join-Path $root $input.path)).Hash -ne $input.sha256){throw 'Verified plugin source changed'}}
foreach($file in $proof.pluginHashes){if((Get-FileHash (Join-Path $proof.plugin $file.path)).Hash -ne $file.sha256){throw 'Frozen plugin changed'}}
$server=Get-CimInstance Win32_Process -Filter 'ProcessId=60404'
if(-not $server -or $server.Name -ne 'opencode.exe'){throw 'Existing approved OpenCode server changed'}
$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
$raw=[IO.File]::ReadAllText($config);$hash=(Get-FileHash $config).Hash;$original=$raw|ConvertFrom-Json
$entries=@($original.plugins|Where-Object {$_.package -match 'r022-global-inherit-20261223$'})
if($entries.Count -ne 1 -or $entries[0].options.enabled -ne $true){throw 'Expected unchanged r022 global registration'}
$from=ConvertTo-Json -Compress -InputObject ([string]$entries[0].package)
$to=ConvertTo-Json -Compress -InputObject ([string]$proof.plugin).Replace('\','/')
$prefix='(?s)('+[regex]::Escape($from)+'\s*,\s*"options"\s*:\s*\{\s*"enabled"\s*:\s*)'
if([regex]::Matches($raw,$prefix+'true').Count -ne 1){throw 'Expected exact plugin enabled flag layout; no rewrite'}
$disabled=[regex]::Replace($raw,$prefix+'true','${1}false')
$new=[regex]::Replace($disabled,$prefix+'false','${1}true').Replace($from,$to)
$null=$disabled|ConvertFrom-Json;$null=$new|ConvertFrom-Json
$listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 6308 -State Listen -ErrorAction SilentlyContinue)
if(@($listeners|Where-Object OwningProcess -ne 60404).Count){throw 'Port belongs to another host; not touched'}
if(-not $Apply){@{plugin=$proof.plugin;pluginOnlyQuiescence=($listeners.Count -gt 0);openCodeRestart=$false;modelCalls=0;applied=$false}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N');$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/plugin-reconnect-'+$id)
$output=Join-Path $root ('artifacts/plugin-reconnect/'+$id)
foreach($directory in @($backup,$output)){
 [void][IO.Directory]::CreateDirectory($directory);$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
 $acl=New-Object Security.AccessControl.DirectorySecurity;$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.before.jsonc')
$result=[ordered]@{status='started';stage='quiesce-plugin';plugin=$proof.plugin;backup=$backup;serverPid=60404;openCodeRestarted=$false;nativeReloadCalls=0;modelCalls=0;workingSecretsChangedByHelper=$false}
function Save {$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')}
function Write-PluginConfig([string]$Text,[string]$ExpectedHash,[string]$Phase){
 if((Get-FileHash $config).Hash -ne $ExpectedHash){throw 'Configuration changed concurrently; no overwrite'}
 $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-reconnect-'+$id+'-'+$Phase+'.tmp')
 [IO.File]::WriteAllText($temporary,$Text,[Text.UTF8Encoding]::new($false))
 [IO.File]::Replace($temporary,$config,(Join-Path $backup ($Phase+'.jsonc')))
}
try {
 Save
 if($listeners.Count -gt 0){
  Write-PluginConfig $disabled $hash 'disable';$hash=(Get-FileHash $config).Hash
  $end=[datetime]::UtcNow.AddSeconds(30)
  do{
   if(-not (Get-Process -Id 60404 -ErrorAction SilentlyContinue)){throw 'OpenCode stopped externally; no service start'}
   $remaining=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 6308 -State Listen -ErrorAction SilentlyContinue)
   if(-not $remaining.Count){break}
   Start-Sleep -Milliseconds 250
  }while([datetime]::UtcNow -lt $end)
  if($remaining.Count){throw 'Old plugin listener still held. Plugin remains disabled; no forced reload/restart was attempted'}
  $result.legacyListenerReleased=$true;Save
 }
 $result.stage='enable-new-plugin';Save
 Write-PluginConfig $new $hash 'enable'
 $result.status='applied-awaiting-client-verification';$result.stage='applied';Save
}catch{$result.status='failed';$result.error=$_.Exception.Message;Save;throw}
finally{Write-Host "Plugin application evidence: $output"}
