param([Parameter(Mandatory=$true)][string]$Candidate,[ValidatePattern('^[0-9A-F]{64}$')][string]$ExpectedConfigHash,[switch]$Apply)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$expected=Join-Path $root 'artifacts/native-required-candidate/59c567a4181c43edb771f97e921eb0b7'
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
if($Candidate -ine [IO.Path]::GetFullPath($expected)){throw 'Only the explicitly approved frozen candidate is accepted'}
$proof=Get-Content (Join-Path $Candidate 'receipt.json') -Raw|ConvertFrom-Json
$before=Get-Content (Join-Path $Candidate 'preflight.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'prepared-not-installed' -or $proof.changedFiles -cne 'src\question-normalizer.mjs' -or @($proof.phases|Where-Object {$_.exit -ne 0}).Count){throw 'Frozen verification required'}
$plugin=Join-Path $root 'artifacts/opencode-staging/r028-question-required-20261224'
if($proof.plugin -ine $plugin){throw 'Unexpected frozen package'}
foreach($file in $proof.hashes){if((Get-FileHash -LiteralPath (Join-Path $plugin $file.path)).Hash -cne $file.sha256){throw 'Frozen package changed'}}
function Assert-Processes {
 foreach($expectedProcess in $before.processes){
  $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $expectedProcess.port -State Listen)
  if($listeners.Count -ne 1 -or $listeners[0].OwningProcess -ne $expectedProcess.pid){throw 'Approved listener changed'}
  $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$expectedProcess.pid)
  if(-not $p -or $p.ExecutablePath -ine $expectedProcess.path -or [datetime]$p.CreationDate.ToUniversalTime() -ne [datetime]$expectedProcess.startUtc -or (Get-FileHash -LiteralPath $p.ExecutablePath).Hash -cne $expectedProcess.sha256){throw 'Approved process identity changed'}
 }
}
Assert-Processes
$native=@($before.processes|Where-Object {$_.port -eq 6308})[0]
if($native.pid -ne 84416){throw 'Outside the approved native host'}
$config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
$configHash=if($ExpectedConfigHash){$ExpectedConfigHash}else{$before.configHash}
if((Get-FileHash -LiteralPath $config).Hash -cne $configHash){throw 'Configuration changed; not overwritten'}
$raw=[IO.File]::ReadAllText($config)
$from=ConvertTo-Json -Compress -InputObject ([string]$before.oldPlugin)
$to=ConvertTo-Json -Compress -InputObject $plugin.Replace('\','/')
if([regex]::Matches($raw,[regex]::Escape($from)).Count -ne 1){throw 'Expected one active old package reference'}
$updated=$raw.Replace($from,$to);$settings=$updated|ConvertFrom-Json
if(@($settings.plugins|Where-Object {$_.package -eq $plugin.Replace('\','/')}).Count -ne 1){throw 'Replacement package not unique'}
if(-not $Apply){@{status='preview-only';package=$plugin;loadedSources=$before.loadedSources;restart=$false;clientReload=$false}|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N')
$output=Join-Path $root ('artifacts/native-required-update/'+$id)
$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/native-required-'+$id)
foreach($directory in @($output,$backup)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
 $acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';backup=$backup;candidate=$Candidate;plugin=$plugin;approvedConfigHash=$configHash;configSwitched=$false;processRestarts=0;clientReloadCalls=0;grantsChanged=$false;pollingChanged=$false;modelCalls=0;testQuestionsCreated=0}
function Save {$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')}
function Inventory([string]$Package,[string]$Leaf){
 & node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $Package *> (Join-Path $output $Leaf)
 if($LASTEXITCODE -ne 0){throw 'Native source inventory failed; no automatic retry'}
 return (Get-Content (Join-Path $output $Leaf) -Raw|ConvertFrom-Json)
}
Push-Location $root
try{
 Save
 $inventory=Inventory $before.oldPlugin 'before.json'
 if(-not $inventory.allActiveSourcesMatch){throw 'An active source differs from the approved old package'}
 $result.loadedSourcesBefore=@($inventory.projects).Count
 Copy-Item -LiteralPath $config -Destination (Join-Path $backup 'opencode.original.jsonc')
 if((Get-FileHash -LiteralPath (Join-Path $backup 'opencode.original.jsonc')).Hash -cne $configHash){throw 'Backup differs from approved configuration'}
 Assert-Processes
 if((Get-FileHash -LiteralPath $config).Hash -cne $configHash){throw 'Configuration changed during preview'}
 $temporary=Join-Path (Split-Path -Parent $config) ('.ainbox-required-'+$id+'.tmp')
 [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($false))
 [IO.File]::Replace($temporary,$config,(Join-Path $backup 'opencode.before-switch.jsonc'))
 $result.configSwitched=$true;Save
 $end=[datetime]::UtcNow.AddSeconds(90)
 do{
  $after=Inventory $plugin 'after.json'
  if($after.allActiveSourcesMatch){break}
  Start-Sleep -Seconds 2
 }while([datetime]::UtcNow -lt $end)
 if(-not $after.allActiveSourcesMatch){throw 'Not all sources switched; no forced reload/restart or automatic rollback'}
 foreach($project in $inventory.projects){if(-not @($after.projects|Where-Object {$_.directory -ieq $project.directory -and @($_.plugins).Count -gt 0}).Count){throw 'Previously loaded source cannot be confirmed'}}
 Assert-Processes
 if((Invoke-RestMethod 'http://127.0.0.1:5220/health').status -ne 'ok'){throw 'Core health not confirmed'}
 if([IO.File]::ReadAllText($config) -cne $updated){throw 'Configuration changed after switch'}
 $result.confirmedLoadedSources=@($after.projects).Count
 $result.configHash=(Get-FileHash -LiteralPath $config).Hash
 $result.status='applied-awaiting-live-question';Save
}catch{$result.status='failed-or-partial-no-auto-retry';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Evidence: $output"}
