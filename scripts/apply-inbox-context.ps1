param([switch]$Apply,[switch]$Resume)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if($Apply -and $Resume){throw 'Choose Apply OR the exact stopped-core checkpoint resume'}
$root=Split-Path -Parent $PSScriptRoot
$evidence=Join-Path $root 'artifacts/inbox-context/c3f3ce4703d547d8833142768a5d539c'
$plan=Get-Content (Join-Path $evidence 'deployment-preview.json') -Raw|ConvertFrom-Json -DateKind String
$proof=Get-Content (Join-Path $evidence 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
if($proof.status -ne 'passed-not-installed' -or $proof.cleanup -ne 'completed' -or $plan.status -ne 'read-only-preview-not-applied'){throw 'Successful frozen verification/preview required'}
foreach($name in @('workspaceSqlite','workspaceHttp','freshUi','browser','fmt','clippy','workspace','build','whitespace')){
 if(@($proof.phases|Where-Object {$_.name -eq $name -and $_.exit -eq 0}).Count -ne 1){throw 'Required successful phase missing'}
}
function Safe-Path([string]$Path){
 for($p=[IO.Path]::GetFullPath($Path);$p;$p=[IO.Path]::GetDirectoryName($p)){
  if((Test-Path -LiteralPath $p) -and ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Updater refuses links/junctions'}
 }
}
function Identity([int]$Port){
 $rows=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $Port -State Listen)
 if($rows.Count -ne 1){throw 'Expected one existing listener'}
 $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$rows[0].OwningProcess)
 @{port=$Port;pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $p.ExecutablePath).Hash}
}
function Assert-Identity($Expected){
 $current=Identity $Expected.port
 if($current.pid -ne $Expected.pid -or $current.path -ine $Expected.path -or $current.sha256 -cne $Expected.sha256 -or [DateTimeOffset]::Parse($current.startUtc).UtcTicks -ne [DateTimeOffset]::Parse($Expected.startUtc).UtcTicks){throw 'Approved process identity changed; no further lifecycle action'}
}
$app=Join-Path $env:LOCALAPPDATA 'AInbox/app';$candidate=Join-Path $evidence 'candidate';$ui=Join-Path $app 'ui'
if($plan.app -ine $app -or $plan.core.path -ine (Join-Path $app 'ainbox.exe') -or $plan.core.pid -ne 72996 -or $plan.adapter.pid -ne 72732 -or $plan.native.pid -ne 61420){throw 'Outside the explicitly approved process scope'}
if($plan.core.sha256 -cne '04D5DACA9027FC55D199346A5D6CBC87C2E1F5D5F499E92770F3A9A2470ADF5C' -or $plan.core.startUtc -cne '2026-12-23T20:12:58.6084110Z'){throw 'Approved original core identity differs'}
$assetHashes=@{
 'favicon.ico'='F9102BE80297C0529207607BE5277B4F90BCA89D65988FA1771B91C7894E815F'
 'favicon.png'='31EF5D500BD4E9735AA656095768FCB7C19751E616600A7F0A706033E7A1D245'
 'index.html'='9DBF090F8875EDAF00E8A7F3AD1A2DFB6B504F4AB33C8A9FF90918A36B32D506'
 'main-KUXZGLJV.js'='CE51D0E788908D46D83C6FECD5FA4EB2F998D667CA2A701AD0466422EBCAFEE4'
 'styles-ERF3PB5C.css'='DFE44C6CFAA8AD42DA2BEC0210FAAF04C01D0ED0489E09B969C3BD188CB739F4'
}
if(@($plan.uiAssets).Count -ne $assetHashes.Count -or @($plan.uiAssets.relative|Select-Object -Unique).Count -ne $assetHashes.Count){throw 'Unexpected UI manifest size'}
foreach($path in @($app,$candidate,$ui)){Safe-Path $path}
foreach($input in $proof.inputHashes){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -cne $input.sha256){throw 'Verified source changed'}}
foreach($file in $proof.candidate){Safe-Path $file.path;if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Verified executable changed'}}
foreach($asset in $plan.uiAssets){
 if(-not $assetHashes.ContainsKey($asset.relative) -or $asset.sha256 -cne $assetHashes[$asset.relative]){throw 'Wrong agreed UI asset/address'}
 $source=Join-Path (Join-Path $candidate 'ui') $asset.relative;Safe-Path $source
 if((Get-FileHash -LiteralPath $source).Hash -cne $asset.sha256){throw 'Verified UI changed'}
 $target=Join-Path $ui $asset.relative;Safe-Path $target
 if($asset.relative -ne 'index.html' -and (Test-Path -LiteralPath $target) -and (Get-FileHash -LiteralPath $target).Hash -cne $asset.sha256){throw 'Existing non-index UI asset differs; not overwritten'}
}
foreach($process in @($plan.adapter,$plan.native)){Assert-Identity $process}
if(-not $Resume){Assert-Identity $plan.core}
if((Get-FileHash -LiteralPath $plan.pluginConfigPath).Hash -cne $plan.pluginConfigHash){throw 'Plugin configuration changed; not overwritten'}
if((Get-FileHash -LiteralPath (Join-Path $candidate 'ainbox.exe')).Hash -cne '5FAF81B37D41E4D22893474D6CE6B9B11D0E2F6A2022D8B9E93BC4DF000A361E'){throw 'Wrong agreed candidate'}
if(-not $Apply -and -not $Resume){@{status='validated-preview-not-applied';corePid=$plan.core.pid;coreRestarts=1;adapterRestarts=0;nativeRestarts=0;uiAssets=$plan.uiAssets.Count;autostartChanged=$false}|ConvertTo-Json;return}
$id=if($Resume){'eb7b4f58c44242858fe89d20548586f2'}else{[guid]::NewGuid().ToString('N')}
$output=Join-Path $root ('artifacts/inbox-context-update/'+$id);$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/inbox-context-'+$id)
if($Resume){
 $previous=Get-Content (Join-Path $output 'receipt.json') -Raw|ConvertFrom-Json -DateKind String
 if($previous.status -ne 'failed-or-partial-no-auto-retry' -or -not $previous.coreStopped -or $previous.newCorePid -or $previous.coreRestarts -ne 0 -or $previous.backup -ine $backup){throw 'Not the exact pending first-start checkpoint; no repeat'}
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue){throw 'Core port already owned; no start or stop'}
 if(Get-Process -Id 72996 -ErrorAction SilentlyContinue){throw 'Old PID exists; not touched'}
 if((Get-FileHash -LiteralPath $plan.core.path).Hash -cne '5FAF81B37D41E4D22893474D6CE6B9B11D0E2F6A2022D8B9E93BC4DF000A361E'){throw 'Installed candidate differs'}
 if((Get-FileHash -LiteralPath (Join-Path $ui 'index.html')).Hash -cne (Get-FileHash -LiteralPath (Join-Path $backup 'ui/index.html')).Hash){throw 'Old index checkpoint differs'}
 [IO.File]::Copy((Join-Path $output 'receipt.json'),(Join-Path $output 'before-resume.json'),$false)
 $result=[ordered]@{};foreach($property in $previous.PSObject.Properties){$result[$property.Name]=$property.Value}
 $result.status='resuming-existing-first-start';$result['resumedFromCheckpoint']=$true
 $result['initialFailure']=$result.error;$result.Remove('error')
}else{
foreach($directory in @($output,$backup)){
 [void][IO.Directory]::CreateDirectory($directory)
 $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User;$acl=New-Object Security.AccessControl.DirectorySecurity
 $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
 $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
 Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='started';stage='backup';backup=$backup;verification=$evidence;oldCore=$plan.core;newCorePid=$null;coreStopped=$false;coreRestarts=0;adapter=$plan.adapter;native=$plan.native;adapterRestarts=0;nativeRestarts=0;pluginChanged=$false;autostartChanged=$false;explicitBotCalls=0;modelCalls=0;servedUiAssets=0;ownerUiAuthenticated=$false}
}
function Save {$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $output ($Name+'.log'));if($LASTEXITCODE -ne 0){throw "$Name failed; inspect private evidence"};Write-Host "$Name passed"}
Push-Location $root
try{
 Save
 if(-not $Resume){
 Copy-Item -LiteralPath $plan.core.path -Destination (Join-Path $backup 'ainbox.previous.exe')
 if(Test-Path (Join-Path $app 'ainbox.pdb')){Copy-Item -LiteralPath (Join-Path $app 'ainbox.pdb') -Destination (Join-Path $backup 'ainbox.previous.pdb')}
 Copy-Item -LiteralPath $ui -Destination (Join-Path $backup 'ui') -Recurse
 Phase onlineCoreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'online-core.sqlite3')}
 foreach($leaf in @('telegram-setup.sqlite3','telegram-consumer.sqlite3')){Phase $leaf {node scripts/telegram-upgrade-state.cjs --backup-adapter (Join-Path $app ('telegram/state/'+$leaf)) (Join-Path $backup $leaf)}}
 Phase workerBefore {node scripts/read-telegram-worker-status.cjs $app}
 foreach($process in @($plan.core,$plan.adapter,$plan.native)){Assert-Identity $process}
 if((Get-FileHash -LiteralPath $plan.pluginConfigPath).Hash -cne $plan.pluginConfigHash){throw 'Plugin configuration changed before stop'}
 $result.stage='stop-only-approved-core';Save
 $process=Get-Process -Id $plan.core.pid;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Approved core did not exit'}
 $result.coreStopped=$true;Save
 if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue){throw 'Core port acquired by a foreign process; not stopped'}
 Phase stoppedCoreBackup {node scripts/backup-sqlite-deploy.cjs --backup (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 Phase frozenCore {node scripts/backup-sqlite-deploy.cjs --compare (Join-Path $app 'ainbox.sqlite3') (Join-Path $backup 'core.sqlite3')}
 [IO.File]::Copy((Join-Path $candidate 'ainbox.exe'),$plan.core.path,$true)
 [IO.File]::Copy((Join-Path $candidate 'ainbox.pdb'),(Join-Path $app 'ainbox.pdb'),$true)
 }
 $result.stage='switch-ui-index';Save
 foreach($asset in $plan.uiAssets|Sort-Object @{Expression={if($_.relative -eq 'index.html'){1}else{0}}}){
  $source=Join-Path (Join-Path $candidate 'ui') $asset.relative;$target=Join-Path $ui $asset.relative
  if($asset.relative -eq 'index.html'){
   $temp=Join-Path $ui ('.inbox-context-'+$id+'.tmp')
   if(Test-Path -LiteralPath $temp){if(-not $Resume -or (Get-FileHash -LiteralPath $temp).Hash -cne $asset.sha256){throw 'Existing temporary index differs'}}else{[IO.File]::Copy($source,$temp,$false)}
   $indexBackup=Join-Path $backup 'index.before-switch.html'
   if(Test-Path -LiteralPath $indexBackup){throw 'Index switch backup already exists; inspect checkpoint, do not repeat'}
   [IO.File]::Replace($temp,$target,$indexBackup)
  }elseif(-not (Test-Path -LiteralPath $target)){
   [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target));[IO.File]::Copy($source,$target,$false)
  }
  if((Get-FileHash -LiteralPath $target).Hash -cne $asset.sha256){throw 'Installed UI differs'}
 }
 if((Get-FileHash -LiteralPath $plan.core.path).Hash -cne (Get-FileHash -LiteralPath (Join-Path $candidate 'ainbox.exe')).Hash){throw 'Installed executable differs'}
 $result.stage='start-approved-core';Save
 $environment=@{};foreach($entry in Get-ChildItem Env:|Where-Object {$_.Name.StartsWith('AINBOX_')}){$environment[$entry.Name]=$entry.Value}
 try{
  foreach($name in $environment.Keys){Remove-Item -LiteralPath ('Env:'+$name)}
  $env:AINBOX_UI_DIR=$ui
  $new=Start-Process -FilePath $plan.core.path -ArgumentList @('serve-core','127.0.0.1:5220') -WorkingDirectory $app -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'core.stdout.log') -RedirectStandardError (Join-Path $output 'core.stderr.log') -PassThru
 }finally{
  Get-ChildItem Env:|Where-Object {$_.Name.StartsWith('AINBOX_')}|ForEach-Object {Remove-Item -LiteralPath ('Env:'+$_.Name)}
  foreach($name in $environment.Keys){[Environment]::SetEnvironmentVariable($name,$environment[$name])}
 }
 $result.newCorePid=$new.Id;$result.coreRestarts=1;Save
 $end=[datetime]::UtcNow.AddSeconds(30);$ready=$false
 do{
  $new.Refresh();if($new.HasExited){throw 'New core exited; no automatic retry or rollback'}
  $ports=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue)
  if($ports.Count){if($ports.Count -ne 1 -or $ports[0].OwningProcess -ne $new.Id){throw 'A foreign owner acquired the port'};$ready=(Invoke-RestMethod 'http://127.0.0.1:5220/health').status -eq 'ok'}
  if(-not $ready){Start-Sleep -Milliseconds 100}
 }while(-not $ready -and [datetime]::UtcNow -lt $end)
 if(-not $ready -or (Invoke-RestMethod 'http://127.0.0.1:5220/admin/auth/status').registered -ne $true){throw 'Healthy registered core not confirmed'}
 Assert-Identity $plan.adapter;Assert-Identity $plan.native
 if((Get-FileHash -LiteralPath $plan.pluginConfigPath).Hash -cne $plan.pluginConfigHash){throw 'Plugin configuration changed'}
 Phase preservedState {node scripts/telegram-upgrade-state.cjs --verify-inbox-context $app $backup}
 $http=[Net.Http.HttpClient]::new()
 try{foreach($asset in $plan.uiAssets){
  $uri=if($asset.relative -eq 'index.html'){'http://127.0.0.1:5220/'}else{'http://127.0.0.1:5220/ui-assets/'+$asset.relative.Replace('\','/')}
  $bytes=$http.GetByteArrayAsync($uri).GetAwaiter().GetResult();$hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
  if($hash -cne $asset.sha256){throw 'Served UI differs from verified assets'};$result.servedUiAssets++
 }}finally{$http.Dispose()}
 Phase workerAfter {node scripts/read-telegram-worker-status.cjs $app}
 $result.status='installed-preserved-awaiting-owner-ui';$result.stage='installed';Save
}catch{$result.status='failed-or-partial-no-auto-retry';$result.error=$_.Exception.Message;Save;throw}
finally{Pop-Location;Write-Host "Evidence: $output"}
