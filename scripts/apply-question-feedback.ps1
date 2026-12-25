param([Parameter(Mandatory=$true)][string]$Candidate,[string]$ResumeFrom,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
if($Candidate -ine [IO.Path]::GetFullPath((Join-Path $root 'artifacts/question-feedback-candidate/15ec047b8cc945d0bf1ad1b384a1a419'))){throw 'Only the approved candidate accepted'}
$proof=Get-Content (Join-Path $Candidate 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
if($proof.status -ne 'prepared-not-installed' -or @($proof.phases|Where-Object {$_.exit -ne 0}).Count -or $proof.changedPluginFiles -cne 'src\question-bridge.mjs'){throw 'Successful frozen proof required'}
$plugin=Join-Path $root 'artifacts/opencode-staging/r029-question-feedback-20261224'
if($proof.plugin -ine $plugin){throw 'Unexpected plugin destination'}
foreach($file in $proof.preserved){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Frozen adapter changed'}}
foreach($file in $proof.pluginHashes){if((Get-FileHash -LiteralPath (Join-Path $plugin $file.path)).Hash -cne $file.sha256){throw 'Frozen plugin changed'}}
$newExe=Join-Path $Candidate 'adapter/ainbox-telegram.exe'
if((Get-FileHash -LiteralPath $newExe).Hash -cne '762779D8072A0E79BB1844A6BECFC7646EF24F8524AA6257B6C57BAA75D4C89D'){throw 'Outside the verified executable scope'}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$state=Join-Path $app 'telegram/state';$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
function Identity([int]$Port){
 $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen)
 if($listeners.Count -ne 1){throw 'Expected one approved listener'}
 $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listeners[0].OwningProcess)
 return @{port=$Port;pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $p.ExecutablePath).Hash}
}
function Assert-Identity($Expected){
 $current=Identity $Expected.port
 if($current.pid -ne $Expected.pid -or $current.path -ine $Expected.path -or [DateTimeOffset]::Parse($current.startUtc).UtcTicks -ne [DateTimeOffset]::Parse($Expected.startUtc).UtcTicks -or $current.sha256 -cne $Expected.sha256){throw 'Approved process identity changed; no lifecycle action'}
}
$core=@($proof.processes|Where-Object {$_.port -eq 5220})[0];$adapter=@($proof.processes|Where-Object {$_.port -eq 5223})[0];$native=@($proof.processes|Where-Object {$_.port -eq 6308})[0]
if($core.pid -ne 72996 -or $adapter.pid -ne 85200 -or $native.pid -ne 84416 -or $adapter.path -ine (Join-Path $app 'telegram/ainbox-telegram.exe')){throw 'Outside the explicitly approved process scope'}
foreach($process in $proof.processes){Assert-Identity $process}
$resumed=$null;$addressed=$null
if($ResumeFrom){
 $ResumeFrom=(Resolve-Path -LiteralPath $ResumeFrom).Path
 if($ResumeFrom -ine [IO.Path]::GetFullPath((Join-Path $root 'artifacts/question-feedback-update/2bb62dbaafc340ffad970ed031e2d004'))){throw 'Only the known partial attempt may resume'}
 $resumed=Get-Content (Join-Path $ResumeFrom 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
 if($resumed.status -ne 'failed-or-partial-no-auto-retry' -or $resumed.pluginSwitched -ne $true -or $resumed.adapterRestarted -ne $false -or $resumed.newAdapterPid){throw 'Partial outcome cannot safely resume'}
 $original=Join-Path $resumed.backup 'opencode.original.jsonc'
 if((Get-FileHash -LiteralPath $original).Hash -cne $proof.configHash){throw 'Original configuration backup changed'}
 $raw=[IO.File]::ReadAllText($original)
 $addressed=Get-Content (Join-Path $ResumeFrom 'addressed-source-state.json') -Raw|ConvertFrom-Json
 if(-not $addressed.allActiveSourcesMatch){throw 'Addressed source verification is missing'}
}else{
 if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Configuration changed since preparation; preserved without overwrite'}
 $raw=[IO.File]::ReadAllText($config)
}
$from=ConvertTo-Json -Compress -InputObject ([string]$proof.oldPlugin)
$to=ConvertTo-Json -Compress -InputObject $plugin.Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Expected one unchanged global package reference'}
$updated=$raw.Replace($from,$to);$null=$updated|ConvertFrom-Json
if($resumed -and [IO.File]::ReadAllText($config) -cne $updated){throw 'Configuration differs from the already applied exact package switch'}
if(-not $Apply){@{status='preview-only';adapterPid=$adapter.pid;plugin=$plugin;journalUpgrade='5->6';coreRestart=$false;openCodeRestart=$false;clientReload=$false}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N');$output=Join-Path $root ('artifacts/question-feedback-update/'+$id);$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/question-feedback-'+$id)
foreach($directory in @($output,$backup)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';stage='backup';candidate=$Candidate;backup=$backup;corePid=$core.pid;oldAdapterPid=$adapter.pid;newAdapterPid=$null;nativePid=$native.pid;adapterRestarted=$false;pluginSwitched=$false;coreRestarted=$false;nativeRestarted=$false;clientReloadCalls=0;grantsChanged=$false;pollingSettingsChanged=$false;autostartChanged=$false;modelCalls=0;explicitTestBotCalls=0}
$result.resumedFrom=$ResumeFrom;$result.pluginSwitchRepeated=$false
function Save {$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$PhaseName,[scriptblock]$Action){& $Action *> (Join-Path $output ($PhaseName+'.log'));if($LASTEXITCODE -ne 0){throw "$PhaseName failed; inspect private evidence"};Write-Host "$PhaseName passed"}
Push-Location $root
try{
 Save
 Phase inspectJournal {node scripts/telegram-upgrade-state.cjs --inspect-questions $app}
 $journal=Get-Content (Join-Path $output 'inspectJournal.log') -Raw|ConvertFrom-Json
 if($journal.journalVersion -ne 5){throw 'Expected live journalv5; no update or reset attempted'}
 Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
 Copy-Item -LiteralPath $adapter.path -Destination (Join-Path $backup 'ainbox-telegram.previous.exe')
 Phase coreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 $result.stage='switch-plugin';Save
 if(-not $resumed){
  if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Configuration changed during backup; not overwritten'}
  $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-feedback-'+$id+'.tmp')
  [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false))
  [IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
 }elseif([IO.File]::ReadAllText($config) -cne $updated){throw 'Configuration changed during resume backup; preserved without overwrite'}
 $result.pluginSwitched=$true;Save
 $end=[datetime]::UtcNow.AddSeconds(90);$settled=$false
 do{
  Phase nativeSources {node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $plugin}
  $inventory=Get-Content (Join-Path $output 'nativeSources.log') -Raw|ConvertFrom-Json
  $settled=$inventory.allActiveSourcesMatch
  if(-not $settled){Start-Sleep -Seconds 2}
 }while(-not $settled -and [datetime]::UtcNow -lt $end)
 if(-not $settled){throw 'Loaded sources not confirmed; adapter left running, no forced reload'}
 $before=Get-Content (Join-Path $Candidate 'currentSources.log') -Raw|ConvertFrom-Json
 foreach($project in $before.projects){
  $present=@($inventory.projects|Where-Object {$_.directory -ieq $project.directory -and @($_.plugins).Count -gt 0}).Count -gt 0
  $confirmedAddress=$resumed -and @($addressed.projects|Where-Object {$_.directory -ieq $project.directory -and @($_.plugins|Where-Object {$_.state -eq 'active' -and $_.expectedPackage}).Count -eq 1}).Count -gt 0
  if(-not $present -and -not $confirmedAddress){throw 'Previously loaded source cannot be confirmed'}
 }
 $result.confirmedOriginalSources=@($before.projects).Count
 $result.confirmedLoadedSources=@($inventory.projects).Count;$result.stage='stop-only-approved-adapter';Save
 Assert-Identity $adapter;Assert-Identity $core;Assert-Identity $native
 $process=Get-Process -Id $adapter.pid;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Approved adapter did not exit'}
 $result.adapterRestarted=$true;Save
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue){throw 'Foreign owner took adapter port; not stopped'}
 foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $state $leaf) (Join-Path $backup $leaf)}}
 [IO.File]::Copy($newExe,$adapter.path,$true)
 if((Get-FileHash -LiteralPath $adapter.path).Hash -cne (Get-FileHash -LiteralPath $newExe).Hash){throw 'Installed adapter differs'}
 $result.stage='start-approved-adapter';Save
 $new=Start-Process -FilePath $adapter.path -ArgumentList ('--state-dir "'+$state+'" serve') -WorkingDirectory (Split-Path -Parent $adapter.path) -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'adapter.stdout.log') -RedirectStandardError (Join-Path $output 'adapter.stderr.log') -PassThru
 $result.newAdapterPid=$new.Id;Save;$end=[datetime]::UtcNow.AddSeconds(30);$ready=$false
 do{
  $new.Refresh();if($new.HasExited){throw 'New adapter exited; no fallback or automatic rollback'}
  $ports=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue)
  if($ports.Count){if($ports.Count -ne 1 -or $ports[0].OwningProcess -ne $new.Id){throw 'Foreign owner took adapter port'};$ready=$true;break}
  Start-Sleep -Milliseconds 100
 }while([datetime]::UtcNow -lt $end)
 if(-not $ready){throw 'New adapter listener timed out'}
 Assert-Identity $core;Assert-Identity $native
 if((Invoke-RestMethod 'http://127.0.0.1:5220/health').status -ne 'ok'){throw 'Core health not confirmed'}
 Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify-feedback $app $backup}
 if([IO.File]::ReadAllText($config) -cne $updated){throw 'Global configuration changed after switch; not overwritten'}
 $result.status='applied-awaiting-live-question';$result.stage='installed';Save
}catch{$result.status='failed-or-partial-no-auto-retry';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Evidence: $output"}
