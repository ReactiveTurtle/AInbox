param([switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$candidate=Join-Path $root 'artifacts/completion-popup-ready/194629c2532c439d954bbc35dffc735b'
$proof=Get-Content (Join-Path $candidate 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
if($proof.status -ne 'prepared-not-installed' -or (($proof.changedFiles|Sort-Object) -join ',') -cne 'src\tui.tsx,src\watch-menu.mjs'){throw 'Only the approved two-file candidate is accepted'}
$plugin=Join-Path $root 'artifacts/opencode-staging/r030-completion-popups-20261224'
if($proof.plugin -ine $plugin){throw 'Unexpected candidate path'}
foreach($file in $proof.hashes){if((Get-FileHash -LiteralPath (Join-Path $plugin $file.path)).Hash -cne $file.sha256){throw 'Frozen candidate changed'}}
function Assert-Processes {
 foreach($expected in $proof.processes){
  $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $expected.port -State Listen)
  if($listeners.Count -ne 1 -or $listeners[0].OwningProcess -ne $expected.pid){throw 'Existing listener identity changed'}
  $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$expected.pid)
  if(-not $p -or $p.ExecutablePath -ine $expected.path -or $p.CreationDate.ToUniversalTime().Ticks -ne [DateTimeOffset]::Parse($expected.startUtc).UtcTicks -or (Get-FileHash -LiteralPath $p.ExecutablePath).Hash -cne $expected.sha256){throw 'Existing process identity changed'}
 }
}
Assert-Processes
$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Configuration changed; not overwritten'}
$raw=[IO.File]::ReadAllText($config)
$from=ConvertTo-Json -Compress -InputObject ([string]$proof.oldPlugin)
$to=ConvertTo-Json -Compress -InputObject $plugin.Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Expected one unchanged old package reference'}
$updated=$raw.Replace($from,$to);$null=$updated|ConvertFrom-Json
if(-not $Apply){@{status='preview-only';plugin=$plugin;restart=$false;clientReload=$false}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N')
$output=Join-Path $root ('artifacts/completion-popup-update/'+$id)
$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/completion-popup-'+$id)
foreach($directory in @($output,$backup)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';candidate=$candidate;backup=$backup;plugin=$plugin;configSwitched=$false;processRestarts=0;clientReloadCalls=0;watchSetCalls=0;modelCalls=0;botCalls=0;autostartChanged=$false}
function Save {$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')}
$nativePid=@($proof.processes|Where-Object {$_.port -eq 6308})[0].pid
function Inventory([string]$Package,[string]$Leaf,[string[]]$Directories=@()){
 node integrations/opencode/scripts/preview-completion-update.mjs $nativePid $Package @Directories *> (Join-Path $output $Leaf)
 if($LASTEXITCODE -ne 0){throw 'Source metadata read failed; no forced reload or restart'}
 return (Get-Content (Join-Path $output $Leaf) -Raw|ConvertFrom-Json)
}
Push-Location $root
try{
 Save
 $before=Inventory $proof.oldPlugin 'before.json'
 if(-not $before.allActiveSourcesMatch -or -not @($before.projects).Count){throw 'Existing sources differ from the approved old package'}
 Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
 if((Get-FileHash -LiteralPath (Join-Path $backup 'opencode.original.jsonc')).Hash -cne $proof.configHash){throw 'Configuration backup differs'}
 Assert-Processes
 if((Get-FileHash -LiteralPath $config).Hash -cne $proof.configHash){throw 'Configuration changed during backup'}
 $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-popup-'+$id+'.tmp')
 [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false))
 [IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
 $result.configSwitched=$true;Save
 $end=[datetime]::UtcNow.AddSeconds(90)
 do{
  $after=Inventory $plugin 'after.json'
  if($after.allActiveSourcesMatch -and @($after.projects).Count){break}
  Start-Sleep -Seconds 2
 }while([datetime]::UtcNow -lt $end)
 if(-not $after.allActiveSourcesMatch -or -not @($after.projects).Count){throw 'Not all current sources confirmed; no forced reload or automatic rollback'}
 $missing=@($before.projects|Where-Object {$directory=$_.directory;-not @($after.projects|Where-Object {$_.directory -ieq $directory}).Count}|ForEach-Object {$_.directory})
 if($missing.Count){
  $addressed=Inventory $plugin 'addressed.json' $missing
  if(-not $addressed.allActiveSourcesMatch -or @($addressed.projects).Count -ne $missing.Count){throw 'Previously loaded context not confirmed'}
 }
 Assert-Processes
 if([IO.File]::ReadAllText($config) -cne $updated){throw 'Configuration changed after switch; not overwritten'}
 if((Invoke-RestMethod 'http://127.0.0.1:5220/health').status -ne 'ok'){throw 'Existing core health not confirmed'}
 $windows=Join-Path $root ('artifacts/completion-controls-update/popup-'+$id)
 [void][IO.Directory]::CreateDirectory($windows)
 & ./scripts/check-completion-client-windows.ps1 -Output (Join-Path $windows 'after.json') -SessionLabel 'Итоги: эта сессия' -GlobalLabel 'Итоги: все проекты' *> (Join-Path $output 'windows.log')
 $observed=Get-Content (Join-Path $windows 'after.json') -Raw|ConvertFrom-Json
 $result.confirmedOriginalSources=@($before.projects).Count;$result.confirmedCurrentSources=@($after.projects).Count
 $result.windowEvidence=$windows;$result.visibleUpdatedWindows=$observed.visibleNewControls;$result.unconfirmedWindows=$observed.unconfirmedWindows
 $result.allClientsVerified=$false;$result.hiddenTabsVerified=$false
 $result.status='applied-source-inventory-confirmed';Save
}catch{$result.status='failed-or-partial-no-auto-retry';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Evidence: $output"}
