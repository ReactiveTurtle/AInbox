param([Parameter(Mandatory=$true)][string]$Candidate,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
if(-not $Candidate.StartsWith((Join-Path $root 'artifacts/completion-controls-candidate')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only frozen task candidate accepted'}
$proof=Get-Content (Join-Path $Candidate 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
if($proof.status -ne 'prepared-not-installed' -or $proof.installed -ne $false -or -not $proof.native.allActiveSourcesMatch){throw 'Prepared successful proof required'}
foreach($file in $proof.preserved){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Frozen core/UI changed'}}
foreach($file in $proof.pluginHashes){if((Get-FileHash -LiteralPath (Join-Path $proof.plugin $file.path)).Hash -cne $file.sha256){throw 'Frozen plugin changed'}}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
foreach($path in @($app,$Candidate,$proof.plugin)){
 for($p=[IO.Path]::GetFullPath($path);$p;$p=[IO.Path]::GetDirectoryName($p)){
  if((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Update refuses links/junctions'}
 }
}
function Identity([int]$Port){
 $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen)
 if($listeners.Count -ne 1){throw 'Expected one approved listener'}
 $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listeners[0].OwningProcess)
 return @{port=$Port;pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $p.ExecutablePath).Hash}
}
function Assert-Identity($Expected){
 $current=Identity $Expected.port
 if($current.pid -ne $Expected.pid -or $current.path -ine $Expected.path -or $current.sha256 -cne $Expected.sha256 -or [datetime]$current.startUtc -ne [datetime]$Expected.startUtc){throw 'Approved process identity changed; not stopped or replaced'}
}
foreach($process in $proof.processes){Assert-Identity $process}
$core=@($proof.processes|Where-Object {$_.port -eq 5220})[0];$adapter=@($proof.processes|Where-Object {$_.port -eq 5223})[0];$native=@($proof.processes|Where-Object {$_.port -eq 6308})[0]
if($core.pid -ne 94944 -or $core.path -ine (Join-Path $app 'ainbox.exe') -or $adapter.pid -ne 85200 -or $native.pid -ne 84416){throw 'Outside the explicitly approved process scope'}
$raw=[IO.File]::ReadAllText($config)
if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Global configuration changed; no overwrite'}
$from=ConvertTo-Json -Compress -InputObject ([string]$proof.oldPlugin)
$to=ConvertTo-Json -Compress -InputObject ([string]$proof.plugin).Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Expected one unchanged global package reference'}
$updated=$raw.Replace($from,$to);$null=$updated|ConvertFrom-Json
if(-not $Apply){@{status='preview-only';corePid=$core.pid;adapterRestart=$false;openCodeRestart=$false;clientReload=$false;globalPlugin=$proof.plugin;approvedLoadedLocations=@($proof.native.projects).Count}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N');$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/completion-controls-'+$id);$output=Join-Path $root ('artifacts/completion-controls-update/'+$id)
foreach($directory in @($backup,$output)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
 $acl=New-Object Security.AccessControl.DirectorySecurity;$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';stage='backup';backup=$backup;candidate=$Candidate;oldCorePid=$core.pid;newCorePid=$null;adapterPid=$adapter.pid;nativePid=$native.pid;coreRestarted=$false;openCodeRestarted=$false;adapterRestarted=$false;clientReloadCalls=0;grantsChanged=$false;pollingChanged=$false;autostartChanged=$false;realTestBotCalls=0;modelCalls=0}
function Save {$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $output ($Name+'.log'));if($LASTEXITCODE -ne 0){throw "$Name failed; inspect private evidence"};Write-Host "$Name passed"}
Push-Location $root
$savedUi=$env:AINBOX_UI_DIR
try{
 Save
 Copy-Item -LiteralPath $core.path -Destination (Join-Path $backup 'ainbox.previous.exe')
 Copy-Item -LiteralPath (Join-Path $app 'ui') -Destination (Join-Path $backup 'ui') -Recurse
 Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
 Phase coreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $app ('telegram/state/'+$leaf)) (Join-Path $backup $leaf)}}
 $result.stage='switch-plugin';Save
 if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Configuration changed during backup; preserved without overwrite'}
 $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-completion-'+$id+'.tmp')
 [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false))
 [IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
 $result.pluginSwitched=$true;Save
 # Watcher settling is read-only. Never invoke location.reload or restart native.
 $end=[datetime]::UtcNow.AddSeconds(90);$settled=$false
 do{
  & node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $proof.plugin *> (Join-Path $output 'native-after-switch.json')
  if($LASTEXITCODE -eq 0){$snapshot=Get-Content (Join-Path $output 'native-after-switch.json') -Raw|ConvertFrom-Json;$settled=$snapshot.allActiveSourcesMatch}
  if(-not $settled){Start-Sleep -Seconds 2}
 }while(-not $settled -and [datetime]::UtcNow -lt $end)
 if(-not $settled){throw 'Not all loaded sources switched; core left running, no forced reload attempted'}
 foreach($project in $proof.native.projects){if(-not @($snapshot.projects|Where-Object {$_.directory -ieq $project.directory}).Count){throw 'A previously loaded project cannot be confirmed; core left running'}}
 $result.confirmedSourceLocations=@($snapshot.projects).Count;$result.stage='stop-only-approved-core';Save
 Assert-Identity $core;Assert-Identity $adapter;Assert-Identity $native
 $process=Get-Process -Id $core.pid;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Approved core did not exit'}
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue){throw 'Port taken by another process; not stopped'}
 $result.coreRestarted=$true;$result.stage='copy-core-ui';Save
 [IO.File]::Copy((Join-Path $Candidate 'core/ainbox.exe'),$core.path,$true)
 if((Get-FileHash -LiteralPath $core.path).Hash -cne (Get-FileHash -LiteralPath (Join-Path $Candidate 'core/ainbox.exe')).Hash){throw 'Installed core differs'}
 foreach($asset in Get-ChildItem (Join-Path $Candidate 'ui') -File -Recurse|Sort-Object @{Expression={if($_.Name -eq 'index.html'){1}else{0}}}){
  $relative=[IO.Path]::GetRelativePath((Join-Path $Candidate 'ui'),$asset.FullName);$target=Join-Path (Join-Path $app 'ui') $relative
  [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target));[IO.File]::Copy($asset.FullName,$target,$true)
  if((Get-FileHash -LiteralPath $asset.FullName).Hash -cne (Get-FileHash -LiteralPath $target).Hash){throw 'Installed UI differs'}
 }
 $env:AINBOX_UI_DIR=Join-Path $app 'ui'
 $new=Start-Process -FilePath $core.path -ArgumentList @('serve-core','127.0.0.1:5220') -WorkingDirectory $app -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'core.stdout.log') -RedirectStandardError (Join-Path $output 'core.stderr.log') -PassThru
 $result.newCorePid=$new.Id;$result.stage='verify-restarted-core';Save
 $end=[datetime]::UtcNow.AddSeconds(30);$ready=$false
 do{
  $new.Refresh();if($new.HasExited){throw 'New core exited; no automatic rollback or further process actions'}
  $connections=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue)
  if($connections.Count){if($connections.Count -ne 1 -or $connections[0].OwningProcess -ne $new.Id){throw 'Foreign owner took core port'};$ready=(Invoke-RestMethod 'http://127.0.0.1:5220/health').status -eq 'ok'}
  if(-not $ready){Start-Sleep -Milliseconds 200}
 }while(-not $ready -and [datetime]::UtcNow -lt $end)
 if(-not $ready -or (Invoke-RestMethod 'http://127.0.0.1:5220/admin/auth/status').registered -ne $true){throw 'Existing healthy account not confirmed'}
 Assert-Identity $adapter;Assert-Identity $native
 Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify-completion $app $backup}
 Phase nativeAfterRestart {node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $proof.plugin}
 $afterNative=Get-Content (Join-Path $output 'nativeAfterRestart.log') -Raw|ConvertFrom-Json
 if(-not $afterNative.allActiveSourcesMatch){throw 'Post-restart source inventory differs'}
 $http=[Net.Http.HttpClient]::new()
 try{
  foreach($asset in Get-ChildItem (Join-Path $Candidate 'ui') -File -Recurse){
   $relative=[IO.Path]::GetRelativePath((Join-Path $Candidate 'ui'),$asset.FullName).Replace('\','/')
   $uri=if($relative -eq 'index.html'){'http://127.0.0.1:5220/'}else{'http://127.0.0.1:5220/ui-assets/'+$relative}
   $bytes=$http.GetByteArrayAsync($uri).GetAwaiter().GetResult()
   $sha=[Security.Cryptography.SHA256]::Create()
   try{$hash=[Convert]::ToHexString($sha.ComputeHash($bytes))}finally{$sha.Dispose()}
   if($hash -cne (Get-FileHash -LiteralPath $asset.FullName).Hash){throw 'Served UI differs from frozen candidate'}
  }
  foreach($path in @('/admin/completion-policy','/v1/producers/current/completion-policy')){
   $response=$http.GetAsync('http://127.0.0.1:5220'+$path).GetAwaiter().GetResult()
   try{if([int]$response.StatusCode -ne 404){throw 'Retired policy endpoint still served'}}finally{$response.Dispose()}
  }
 }finally{$http.Dispose()}
 $result.servedUiHashesVerified=$true;$result.retiredPolicyRoutesAbsent=$true
 $result.status='installed-awaiting-owner-ui-and-client-verification';$result.stage='installed';Save
}catch{$result.status='partial-or-failed-no-automatic-retry';$result.error=$_.Exception.Message;Save;throw}
finally{$env:AINBOX_UI_DIR=$savedUi;Pop-Location;Write-Host "Application evidence: $output"}
