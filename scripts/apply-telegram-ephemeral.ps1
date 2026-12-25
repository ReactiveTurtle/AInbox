param([switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$evidence=Join-Path $root 'artifacts/telegram-identity/774d9e6605eb4f9c8052c5e78eed57b8'
$proof=Get-Content (Join-Path $evidence 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'passed-not-installed'){throw 'Successful candidate verification required'}
foreach($name in @('identity','questionFlow','fmt','clippy','workspace','build','whitespace')){
 if(@($proof.phases|Where-Object {$_.name -eq $name -and $_.exit -eq 0}).Count -ne 1){throw 'Required successful verification phase missing'}
}
$candidate=Join-Path $evidence 'candidate/ainbox-telegram.exe'
$candidateHash='C29FF43C262ED02C3C997A1D4563768F942B7B3C6BD2A92F25D3F05CF3CF6D19'
if((Get-FileHash -LiteralPath $candidate).Hash -cne $candidateHash){throw 'Verified executable changed'}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$installed=Join-Path $app 'telegram/ainbox-telegram.exe';$state=Join-Path $app 'telegram/state'
function Identity([int]$Port){
 $rows=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen)
 if($rows.Count -ne 1){throw 'Expected one existing listener'}
 $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$rows[0].OwningProcess)
 return @{port=$Port;pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $p.ExecutablePath).Hash}
}
function Assert-Identity($Expected){
 $current=Identity $Expected.port
 if($current.pid -ne $Expected.pid -or $current.path -ine $Expected.path -or $current.sha256 -cne $Expected.sha256 -or [DateTimeOffset]::Parse($current.startUtc).UtcTicks -ne [DateTimeOffset]::Parse($Expected.startUtc).UtcTicks){throw 'Existing process identity changed; no further lifecycle action'}
}
$core=Identity 5220;$adapter=Identity 5223;$native=Identity 6308
if($adapter.pid -ne 203056 -or $adapter.path -ine $installed -or $adapter.sha256 -cne '762779D8072A0E79BB1844A6BECFC7646EF24F8524AA6257B6C57BAA75D4C89D'){throw 'Outside the approved old adapter scope'}
if($core.pid -ne 72996 -or $core.path -ine (Join-Path $app 'ainbox.exe')){throw 'Unexpected core identity; not touched'}
if(-not $Apply){@{status='preview-only';oldAdapterPid=$adapter.pid;candidateHash=$candidateHash;journalUpgrade='6->7';coreRestart=$false;nativeRestart=$false;autostartChanged=$false}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N');$output=Join-Path $root ('artifacts/telegram-ephemeral-update/'+$id);$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/telegram-ephemeral-'+$id)
foreach($directory in @($output,$backup)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';stage='backup';backup=$backup;candidate=$candidate;candidateHash=$candidateHash;oldAdapter=$adapter;newAdapterPid=$null;adapterStopped=$false;core=$core;native=$native;coreRestarted=$false;nativeRestarted=$false;pluginChanged=$false;autostartChanged=$false;explicitTestBotCalls=0;modelCalls=0}
function Save {$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$PhaseName,[scriptblock]$Action){& $Action *> (Join-Path $output ($PhaseName+'.log'));if($LASTEXITCODE -ne 0){throw "$PhaseName failed; inspect private evidence"};Write-Host "$PhaseName passed"}
Push-Location $root
try{
 Save
 Phase originalState {node scripts/telegram-upgrade-state.cjs --inspect-questions $app}
 $before=Get-Content (Join-Path $output 'originalState.log') -Raw|ConvertFrom-Json
 if($before.journalVersion -ne 6){throw 'Journal is not the expected version; do not repeat installation'}
 Copy-Item -LiteralPath $installed -Destination (Join-Path $backup 'ainbox-telegram.previous.exe')
 Phase coreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 Assert-Identity $adapter;Assert-Identity $core;Assert-Identity $native
 $result.stage='stop-only-approved-adapter';Save
 $process=Get-Process -Id $adapter.pid;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Approved adapter did not exit'}
 $result.adapterStopped=$true;Save
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue){throw 'A foreign owner took the adapter port; not stopped'}
 foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $state $leaf) (Join-Path $backup $leaf)}}
 [IO.File]::Copy($candidate,$installed,$true)
 if((Get-FileHash -LiteralPath $installed).Hash -cne $candidateHash){throw 'Installed executable differs'}
 $result.stage='start-approved-adapter';Save
 $new=Start-Process -FilePath $installed -ArgumentList ('--state-dir "'+$state+'" serve') -WorkingDirectory (Split-Path -Parent $installed) -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'adapter.stdout.log') -RedirectStandardError (Join-Path $output 'adapter.stderr.log') -PassThru
 $result.newAdapterPid=$new.Id;Save;$end=[datetime]::UtcNow.AddSeconds(30);$ready=$false
 do{
  $new.Refresh();if($new.HasExited){throw 'New adapter exited; no automatic rollback or restart'}
  $ports=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue)
  if($ports.Count){if($ports.Count -ne 1 -or $ports[0].OwningProcess -ne $new.Id){throw 'A foreign owner took the adapter port'};$ready=$true;break}
  Start-Sleep -Milliseconds 100
 }while([datetime]::UtcNow -lt $end)
 if(-not $ready){throw 'New adapter readiness timed out'}
 Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify-ephemeral $app $backup}
 Phase worker {node scripts/read-telegram-worker-status.cjs $app}
 $observed=Get-Content (Join-Path $output 'worker.log') -Raw|ConvertFrom-Json
 if(-not $observed.worker.active -or $observed.worker.lastError){throw 'New worker is not active and healthy'}
 Assert-Identity $core;Assert-Identity $native
 if((Invoke-RestMethod 'http://127.0.0.1:5220/health').status -ne 'ok'){throw 'Existing core health not confirmed'}
 $result.status='applied-and-preserved';$result.stage='installed';Save
}catch{$result.status='failed-or-partial-no-auto-retry';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Evidence: $output"}
