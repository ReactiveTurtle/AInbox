param([Parameter(Mandatory=$true)][string]$Candidate,[string]$PreviewEvidence,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
if(-not $Candidate.StartsWith((Join-Path $root 'artifacts/minimum-reply-candidate')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only frozen task candidate accepted'}
$proof=Get-Content -LiteralPath (Join-Path $Candidate 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'staged-not-installed' -or $proof.scope -ne 'questions-ui-adapter-plugin' -or $proof.coreReplacement -ne $false){throw 'Verified question-only candidate required'}
foreach($input in @($proof.inputHashes)+@($proof.maintenanceInputs)){
 if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw 'Verified input changed; no install'}
}
foreach($file in $proof.preserved){if((Get-FileHash -LiteralPath $file.path).Hash -ne $file.sha256){throw 'Frozen candidate changed'}}
foreach($file in $proof.pluginHashes){if((Get-FileHash -LiteralPath (Join-Path $proof.plugin $file.path)).Hash -ne $file.sha256){throw 'Frozen plugin changed'}}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$core=Join-Path $app 'ainbox.exe';$adapter=Join-Path $app 'telegram/ainbox-telegram.exe';$state=Join-Path $app 'telegram/state'
$origin='http://127.0.0.1:5220';$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
foreach($path in @($app,$Candidate,$proof.plugin)){
 for($p=[IO.Path]::GetFullPath($path);$p;$p=[IO.Path]::GetDirectoryName($p)){
  if((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Update refuses links/junctions'}
 }
}
function Identity([int]$Port,[string]$Executable){
 $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen -ErrorAction Stop)
 if($listeners.Count -ne 1){throw 'Expected one owned listener'}
 $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listeners[0].OwningProcess)
 if(-not $p -or $p.ExecutablePath -ine $Executable){throw 'Expected executable does not own listener; not touched'}
 return [ordered]@{pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $Executable).Hash;port=$Port}
}
$raw=[IO.File]::ReadAllText($config);$configHash=(Get-FileHash -LiteralPath $config).Hash;$settings=$raw|ConvertFrom-Json
$entries=@($settings.plugins|Where-Object {$_.package -match 'opencode-staging/r023-listener-upgrade-20261223$'})
if($entries.Count -ne 1 -or $entries[0].options.enabled -ne $true -or $entries[0].options.coreBaseUrl -cne ($origin+'/')){throw 'Expected unchanged r023 global plugin configuration'}
$oldPackage=[string]$entries[0].package
$nativeBinary=(Get-Command opencode -CommandType Application|Select-Object -First 1).Source
$identities=[ordered]@{core=(Identity 5220 $core);adapter=(Identity 5223 $adapter);native=(Identity ([int]$entries[0].options.providerPort) $nativeBinary)}
if($identities.core.sha256 -cne 'BC8A0218A4718E0EBB1F68FD9C4E1961C9E3EC98C880EA91DECF8BA7F7F09F6A'){throw 'Core differs from the previously verified installed slice; no core-skip assumption'}
if((Invoke-RestMethod "$origin/health").status -ne 'ok' -or (Invoke-RestMethod "$origin/admin/auth/status").registered -ne $true){throw 'Existing core health/account required'}
$coreChanges=@(git -C $root diff --name-only HEAD -- src Cargo.toml Cargo.lock)
if($LASTEXITCODE -ne 0 -or $coreChanges.Count){throw 'Core sources changed; this plan cannot skip a core update'}
$from=ConvertTo-Json -Compress -InputObject $oldPackage
$to=ConvertTo-Json -Compress -InputObject ([string]$proof.plugin).Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Ambiguous package reference; configuration preserved'}
$updated=$raw.Replace($from,$to);$null=$updated|ConvertFrom-Json
$maintenance=@('scripts/apply-question-update.ps1','scripts/telegram-upgrade-state.cjs','scripts/backup-sqlite-deploy.cjs','integrations/opencode/scripts/check-question-update.mjs')
$helperHashes=@($maintenance|ForEach-Object {[ordered]@{path=$_;sha256=(Get-FileHash -LiteralPath (Join-Path $root $_)).Hash}})
$snapshot=[ordered]@{candidate=$Candidate;identities=$identities;configHash=$configHash;oldPackage=$oldPackage;newPackage=$proof.plugin;helperHashes=$helperHashes}
Push-Location $root
try{
 $inspection=(& node scripts/telegram-upgrade-state.cjs --inspect-questions $app 2>$null|Out-String)|ConvertFrom-Json
 if($LASTEXITCODE -ne 0 -or $inspection.journalVersion -ne 4 -or $inspection.repliesEnabled -ne $false){throw 'Expected journalv4/replies OFF changed; no install or silent reset'}
 $native=(& node integrations/opencode/scripts/check-question-update.mjs $identities.native.pid $oldPackage $root 'D:/Projects/boy-scout' 2>$null|Out-String)|ConvertFrom-Json
 if($LASTEXITCODE -ne 0 -or $native.status -ne 'passed'){throw 'Existing addressed native proof unavailable'}
 if(-not $Apply){
  $output=Join-Path $root ('artifacts/question-update-preview/'+[guid]::NewGuid().ToString('N'));[void][IO.Directory]::CreateDirectory($output)
  $plan=[ordered]@{status='preview-only';applied=$false;snapshot=$snapshot;native=$native;journal=$inspection;coreRestart=$false;openCodeRestart=$false;
   adapterRestart=$true;uiStaticUpdate=$true;pluginConfigWatcher=$true;grantsChanged=$false;pollingEnabled=$false;autostartChanged=$false}
  $plan|ConvertTo-Json -Depth 10|Set-Content (Join-Path $output 'receipt.json')
  $plan|ConvertTo-Json -Depth 10;Write-Host "Preview evidence: $output";return
 }
 if(-not $PreviewEvidence){throw 'Explicit preview evidence required before Apply'}
 $preview=Get-Content -LiteralPath (Join-Path $PreviewEvidence 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
 if($preview.status -ne 'preview-only' -or ($preview.snapshot|ConvertTo-Json -Depth 10 -Compress) -cne ($snapshot|ConvertTo-Json -Depth 10 -Compress)){throw 'Approved preview changed; obtain a new preview and consent'}
 $id=[guid]::NewGuid().ToString('N');$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/question-update-'+$id);$output=Join-Path $root ('artifacts/question-update/'+$id)
 foreach($directory in @($backup,$output)){
  [void][IO.Directory]::CreateDirectory($directory);$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
  $acl=New-Object Security.AccessControl.DirectorySecurity;$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
  $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
  Set-Acl -LiteralPath $directory -AclObject $acl
 }
 $result=[ordered]@{status='started';stage='backup';backup=$backup;candidate=$Candidate;preview=$PreviewEvidence;corePid=$identities.core.pid;oldAdapterPid=$identities.adapter.pid;
  newAdapterPid=$null;nativePid=$identities.native.pid;coreRestarted=$false;openCodeRestarted=$false;grantsChanged=$false;repliesEnabled=$false;autostartChanged=$false;explicitBotTestCalls=0;modelCalls=0}
 function Save {$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
 function Phase([string]$Name,[scriptblock]$Command){& $Command *> (Join-Path $output ($Name+'.log'));if($LASTEXITCODE -ne 0){throw "$Name failed; inspect private evidence"}}
 try{
  Save
  Copy-Item -LiteralPath $adapter -Destination (Join-Path $backup 'ainbox-telegram.previous.exe')
  Copy-Item -LiteralPath (Join-Path $app 'ui') -Destination (Join-Path $backup 'ui') -Recurse
  Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
  Copy-Item -LiteralPath (Join-Path $app 'telegram-control.json') -Destination (Join-Path $backup 'telegram-control.json')
  Phase coreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
  $result.stage='stop-only-approved-adapter';Save
  if((Identity 5223 $adapter|ConvertTo-Json -Compress) -cne ($identities.adapter|ConvertTo-Json -Compress)){throw 'Adapter identity changed; no stop'}
  $process=Get-Process -Id $identities.adapter.pid;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Approved adapter did not exit'}
  if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue){throw 'Port reacquired by another process; not stopped'}
  foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $state $leaf) (Join-Path $backup $leaf)}}
  $result.stage='copy-static-ui-and-adapter';Save
  foreach($asset in Get-ChildItem (Join-Path $Candidate 'ui') -Recurse -File|Sort-Object @{Expression={if($_.Name -eq 'index.html'){1}else{0}}}){
   $relative=[IO.Path]::GetRelativePath((Join-Path $Candidate 'ui'),$asset.FullName);$target=Join-Path (Join-Path $app 'ui') $relative
   [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target));[IO.File]::Copy($asset.FullName,$target,$true)
   if((Get-FileHash $target).Hash -ne (Get-FileHash $asset.FullName).Hash){throw 'Installed UI differs'}
  }
  $newAdapter=Join-Path $Candidate 'adapter/ainbox-telegram.exe';[IO.File]::Copy($newAdapter,$adapter,$true)
  if((Get-FileHash $newAdapter).Hash -ne (Get-FileHash $adapter).Hash){throw 'Installed adapter differs'}
  $result.stage='start-approved-adapter';Save
  $new=Start-Process -FilePath $adapter -ArgumentList ('--state-dir "'+$state+'" serve') -WorkingDirectory (Split-Path -Parent $adapter) -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'adapter.stdout.log') -RedirectStandardError (Join-Path $output 'adapter.stderr.log') -PassThru
  $result.newAdapterPid=$new.Id;Save;$end=[datetime]::UtcNow.AddSeconds(30)
  do{
   $new.Refresh();if($new.HasExited){throw 'New owned adapter exited; no fallback'}
   $ports=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue)
   if($ports.Count){if($ports.Count -ne 1 -or $ports[0].OwningProcess -ne $new.Id){throw 'Foreign owner acquired adapter port'};break}
   Start-Sleep -Milliseconds 100
  }while([datetime]::UtcNow -lt $end)
  if(-not $ports.Count){throw 'New owned adapter listener timed out'}
  Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify-questions $app $backup}
  $result.stage='switch-plugin-via-config-watcher';Save
  if((Get-FileHash $config).Hash -ne $configHash){throw 'Global config changed concurrently; plugin not switched'}
  $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-questions-'+$id+'.tmp')
  [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false));[IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
  if((Identity 5220 $core|ConvertTo-Json -Compress) -cne ($identities.core|ConvertTo-Json -Compress)){throw 'Core changed externally; no core lifecycle action was attempted'}
  $result.status='installed-awaiting-native-and-client-verification';$result.stage='installed';Save
 }catch{$result.status='failed';$result.error=$_.Exception.Message;Save;throw}
 finally{Write-Host "Application evidence: $output"}
}finally{Pop-Location}
