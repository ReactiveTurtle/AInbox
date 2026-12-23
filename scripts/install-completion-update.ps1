param(
 [Parameter(Mandatory=$true)][string]$Candidate,
 [Parameter(Mandatory=$true)][int]$CoreProcessId,
 [Parameter(Mandatory=$true)][string]$CoreStartUtc,
 [Parameter(Mandatory=$true)][string]$CoreHash,
 [Parameter(Mandatory=$true)][int]$AdapterProcessId,
 [Parameter(Mandatory=$true)][string]$AdapterStartUtc,
 [Parameter(Mandatory=$true)][string]$AdapterHash,
 [switch]$Apply
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
$allowed=Join-Path $root 'artifacts/minimum-reply-candidate'
if(-not $Candidate.StartsWith($allowed+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only frozen task candidates accepted'}
$proof=Get-Content (Join-Path $Candidate 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'staged-not-installed'){throw 'Successful staging proof required'}
foreach($input in $proof.inputHashes){if((Get-FileHash (Join-Path $root $input.path)).Hash -ne $input.sha256){throw 'Verified input changed'}}
foreach($file in $proof.preserved){if((Get-FileHash -LiteralPath $file.path).Hash -ne $file.sha256){throw 'Frozen candidate changed'}}
if(-not $proof.pluginHashes){throw 'Frozen plugin hashes required'}
foreach($file in $proof.pluginHashes){if((Get-FileHash -LiteralPath (Join-Path $proof.plugin $file.path)).Hash -ne $file.sha256){throw 'Frozen plugin changed'}}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$core=Join-Path $app 'ainbox.exe';$adapter=Join-Path $app 'telegram/ainbox-telegram.exe'
$state=Join-Path $app 'telegram/state';$origin='http://127.0.0.1:5220'
function Owned([int]$Id,[string]$Executable,[string]$Start,[string]$Hash){
 $p=Get-CimInstance Win32_Process -Filter "ProcessId=$Id"
 if(-not $p -or $p.ExecutablePath -cne $Executable -or $p.CreationDate.ToUniversalTime().ToString('o') -cne $Start -or (Get-FileHash -LiteralPath $Executable).Hash -ne $Hash){throw 'Approved process identity changed; no stop'}
 return $p
}
$null=Owned $CoreProcessId $core $CoreStartUtc $CoreHash
$null=Owned $AdapterProcessId $adapter $AdapterStartUtc $AdapterHash
foreach($listener in @(@{port=5220;owner=$CoreProcessId},@{port=5223;owner=$AdapterProcessId})){
 $ports=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $listener.port -State Listen -ErrorAction Stop)
 if($ports.Count -ne 1 -or $ports[0].OwningProcess -ne $listener.owner){throw 'Approved process does not own its expected listener'}
}
foreach($path in @($app,$Candidate,$proof.plugin)){
 for($p=[IO.Path]::GetFullPath($path);$p;$p=[IO.Path]::GetDirectoryName($p)){
  if((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Update refuses links/junctions'}
 }
}
if((Invoke-RestMethod "$origin/admin/auth/status").registered -ne $true){throw 'Existing owner account required'}
$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
$raw=[IO.File]::ReadAllText($config);$configHash=(Get-FileHash $config).Hash
$settings=$raw|ConvertFrom-Json
$entries=@($settings.plugins|Where-Object {$_.package -match 'opencode-staging/r020-initdiag-20261222$'})
if($entries.Count -ne 1 -or $entries[0].options.enabled -ne $true -or $entries[0].options.coreBaseUrl -cne ($origin+'/')){throw 'Expected existing global AInbox plugin configuration'}
$from=ConvertTo-Json -Compress -InputObject ([string]$entries[0].package)
$to=ConvertTo-Json -Compress -InputObject ([string]$proof.plugin).Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Ambiguous package reference; configuration preserved'}
$updated=$raw.Replace($from,$to);$null=$updated|ConvertFrom-Json
$plan=@{candidate=$Candidate;core=$CoreProcessId;adapter=$AdapterProcessId;openCodeRestart=$false;plugin=$proof.plugin;repliesEnabled=$false;autostartChanged=$false;applied=$false}
if(-not $Apply){$plan|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N');$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/completion-update-'+$id)
$output=Join-Path $root ('artifacts/completion-update/'+$id)
foreach($directory in @($backup,$output)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';stage='backup';backup=$backup;candidate=$Candidate;newCorePid=$null;newAdapterPid=$null;plugin=$proof.plugin;openCodeRestarted=$false;repliesEnabled=$false;autostartChanged=$false;modelCalls=0;explicitBotTestCalls=0}
function Save {$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$Name,[scriptblock]$Command){& $Command *> (Join-Path $output ($Name+'.log'));if($LASTEXITCODE -ne 0){throw "$Name failed; inspect private evidence"}}
function Wait-Listener([int]$Port,[Diagnostics.Process]$Process){
 $end=[datetime]::UtcNow.AddSeconds(30)
 do{$Process.Refresh();if($Process.HasExited){throw 'New owned process exited; no fallback'}
  $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
  if($listeners.Count){if(@($listeners|Where-Object OwningProcess -ne $Process.Id).Count){throw 'Port belongs to another process; not stopped'};return}
  Start-Sleep -Milliseconds 100
 }while([datetime]::UtcNow -lt $end)
 throw 'Owned listener readiness timeout'
}
Push-Location $root
try {
 Save
 Copy-Item -LiteralPath $core -Destination (Join-Path $backup 'ainbox.previous.exe')
 if(Test-Path (Join-Path $app 'ainbox.pdb')){Copy-Item -LiteralPath (Join-Path $app 'ainbox.pdb') -Destination (Join-Path $backup 'ainbox.previous.pdb')}
 Copy-Item -LiteralPath $adapter -Destination (Join-Path $backup 'ainbox-telegram.previous.exe')
 Copy-Item -LiteralPath (Join-Path $app 'ui') -Destination (Join-Path $backup 'ui') -Recurse
 Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
 Copy-Item -LiteralPath (Join-Path $app 'telegram-control.json') -Destination (Join-Path $backup 'telegram-control.json')
 Phase onlineCoreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'online-core.sqlite3')}
 $result.stage='stop-approved-adapter-and-core';Save
 foreach($entry in @(@{id=$AdapterProcessId;exe=$adapter;start=$AdapterStartUtc;hash=$AdapterHash},@{id=$CoreProcessId;exe=$core;start=$CoreStartUtc;hash=$CoreHash})){
  $null=Owned $entry.id $entry.exe $entry.start $entry.hash
  $p=Get-Process -Id $entry.id;$p.Kill();if(-not $p.WaitForExit(30000)){throw 'Approved process did not exit'}
 }
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220,5223 -State Listen -ErrorAction SilentlyContinue){throw 'A port was reacquired; no other process stopped'}
 Phase coreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 Phase frozenCore {node scripts/backup-sqlite-deploy.cjs --compare (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $state $leaf) (Join-Path $backup $leaf)}}
 $result.stage='install-core-ui-adapter';Save
 Copy-Item -LiteralPath (Join-Path $Candidate 'core/ainbox.exe') -Destination $core -Force
 if(Test-Path (Join-Path $Candidate 'core/ainbox.pdb')){Copy-Item -LiteralPath (Join-Path $Candidate 'core/ainbox.pdb') -Destination (Join-Path $app 'ainbox.pdb') -Force}
 foreach($asset in Get-ChildItem (Join-Path $Candidate 'ui') -Recurse -File){
  $relative=[IO.Path]::GetRelativePath((Join-Path $Candidate 'ui'),$asset.FullName);$target=Join-Path (Join-Path $app 'ui') $relative
  [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target));[IO.File]::Copy($asset.FullName,$target,$true)
  if((Get-FileHash $target).Hash -ne (Get-FileHash $asset.FullName).Hash){throw 'Installed UI differs'}
 }
 Copy-Item -LiteralPath (Join-Path $Candidate 'adapter/ainbox-telegram.exe') -Destination $adapter -Force
 foreach($pair in @(@{source=(Join-Path $Candidate 'core/ainbox.exe');target=$core},@{source=(Join-Path $Candidate 'adapter/ainbox-telegram.exe');target=$adapter})){
  if((Get-FileHash $pair.source).Hash -ne (Get-FileHash $pair.target).Hash){throw 'Installed executable differs'}
 }
 $result.stage='start-core-then-adapter';Save
 $savedUi=$env:AINBOX_UI_DIR;$savedLog=$env:AINBOX_LOG_DIRECTORY
 try {
  $env:AINBOX_UI_DIR=Join-Path $app 'ui';$env:AINBOX_LOG_DIRECTORY=Join-Path $env:LOCALAPPDATA 'AInbox/logs/core'
  $coreProcess=Start-Process -FilePath $core -ArgumentList @('serve-core','127.0.0.1:5220') -WorkingDirectory $app -WindowStyle Hidden -PassThru
 }finally{$env:AINBOX_UI_DIR=$savedUi;$env:AINBOX_LOG_DIRECTORY=$savedLog}
 $result.newCorePid=$coreProcess.Id;Save;Wait-Listener 5220 $coreProcess
 if((Invoke-RestMethod "$origin/health").status -ne 'ok' -or (Invoke-RestMethod "$origin/admin/auth/status").registered -ne $true){throw 'Core health/account check failed'}
 $adapterProcess=Start-Process -FilePath $adapter -ArgumentList ('--state-dir "'+$state+'" serve') -WorkingDirectory (Split-Path -Parent $adapter) -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'adapter.stdout.log') -RedirectStandardError (Join-Path $output 'adapter.stderr.log') -PassThru
 $result.newAdapterPid=$adapterProcess.Id;Save;Wait-Listener 5223 $adapterProcess
 Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify $app $backup}
 $result.stage='switch-global-plugin-reference';Save
 if((Get-FileHash $config).Hash -ne $configHash){throw 'Global config changed concurrently; plugin not switched'}
 $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-update-'+$id+'.tmp')
 [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false))
 [IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
 $result.status='installed-awaiting-client-verification';$result.stage='installed';Save
 Write-Host 'Core/UI/adapter installed; plugin reference switched via watcher. OpenCode not restarted; replies remain OFF.'
}catch{$result.status='failed';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Installation evidence: $output"}
