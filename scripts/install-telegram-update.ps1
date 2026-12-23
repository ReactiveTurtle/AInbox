param(
    [Parameter(Mandatory=$true)][string]$VerificationEvidence,
    [Parameter(Mandatory=$true)][string]$BrowserEvidence,
    [Parameter(Mandatory=$true)][string]$InstalledExecutable,
    [Parameter(Mandatory=$true)][int]$ExpectedProcessId,
    [Parameter(Mandatory=$true)][string]$ExpectedProcessStart,
    [Parameter(Mandatory=$true)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ExpectedInstalledSha256,
    [switch]$Apply
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$origin='http://127.0.0.1:5220';$controlOrigin='http://127.0.0.1:5223'
$app=Split-Path -Parent ([IO.Path]::GetFullPath($InstalledExecutable))
if($app -cne (Join-Path $env:LOCALAPPDATA 'AInbox/app')){throw 'This explicitly approved update only targets the existing per-user AInbox/app installation'}
$evidence=(Resolve-Path -LiteralPath $VerificationEvidence).Path
$browser=(Resolve-Path -LiteralPath $BrowserEvidence).Path
$verified=Get-Content (Join-Path $evidence 'receipt.json') -Raw|ConvertFrom-Json
if($verified.status -ne 'passed' -or $verified.launchMode -cne 'direct-native-without-autostart' -or -not @($verified.phases|Where-Object {$_.name -eq 'directNative' -and $_.exit -eq 0}).Count){throw 'Direct native operational verification has not passed'}
$uiProof=Get-Content (Join-Path $browser 'receipt.json') -Raw|ConvertFrom-Json
if($uiProof.status -ne 'passed'){throw 'Native Chrome verification has not passed'}
if(-not $verified.inputHashes -or -not $uiProof.inputs -or -not $uiProof.uiAssetHashes){throw 'Verification manifests are required'}
foreach($input in $verified.inputHashes){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw "Verified input changed: $($input.path)"}}
foreach($input in $uiProof.inputs|Where-Object {$_.path -like 'web/*' -or $_.path -eq 'scripts/build-workspace-ui.cjs'}){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw 'Verified UI source changed'}}
foreach($input in $uiProof.uiAssetHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Verified UI asset changed'}}
$uiAssets=@(foreach($asset in $uiProof.uiAssetHashes){
    $relative=[IO.Path]::GetRelativePath((Join-Path $root 'web/dist/telegram-verify/browser'),$asset.path)
    if($relative.StartsWith('..') -or [IO.Path]::IsPathRooted($relative)){throw 'Unexpected UI asset path'}
    @{source=$asset.path;destination=(Join-Path (Join-Path $app 'ui') $relative);sha256=$asset.sha256}
})
$core=Join-Path $verified.stagedCoreCandidate 'ainbox.exe'
$adapter=Join-Path $verified.stagedCandidate 'ainbox-telegram.exe'
$coreHash=($verified.preservedCoreArtifacts|Where-Object {$_.leaf -eq 'ainbox.exe'}).sha256
$adapterHash=($verified.preservedAdapterArtifacts|Where-Object {$_.leaf -eq 'ainbox-telegram.exe'}).sha256
if((Get-FileHash $core).Hash -ne $coreHash -or (Get-FileHash $adapter).Hash -ne $adapterHash){throw 'Verified candidate hash differs'}
$sourceBinding=Join-Path (Split-Path -Parent $core) 'telegram-control.json'
if(Test-Path -LiteralPath $sourceBinding){throw 'Staged core already has a binding; inspect before preparation'}
$owner=Get-CimInstance Win32_Process -Filter "ProcessId=$ExpectedProcessId"
if(-not $owner -or $owner.ExecutablePath -cne $InstalledExecutable -or $owner.CreationDate.ToUniversalTime().ToString('o') -cne $ExpectedProcessStart -or $owner.CommandLine -notmatch '\bserve-core\s+127\.0\.0\.1:5220\s*$' -or (Get-FileHash $InstalledExecutable).Hash -ne $ExpectedInstalledSha256){throw 'Working process identity changed; nothing stopped'}
if((Invoke-RestMethod -Uri "$origin/admin/auth/status" -TimeoutSec 5).registered -ne $true){throw 'Expected existing registered account; no update performed'}
$adapterDir=Join-Path $app 'telegram';$stateDir=Join-Path $adapterDir 'state'
$shortcut=Join-Path ([Environment]::GetFolderPath('Startup')) 'AInbox Telegram.lnk'
foreach($path in @($adapterDir,(Join-Path $app 'telegram-control.json'),$shortcut)){if(Test-Path -LiteralPath $path){throw "Existing installation data preserved; inspect before update: $path"}}
foreach($path in @($app,$evidence,$browser)){
    for($current=[IO.Path]::GetFullPath($path);$current;$current=[IO.Path]::GetDirectoryName($current)){
        if((Get-Item -LiteralPath $current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Update refuses links/junctions'}
    }
}
$probe=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,5223)
try{$probe.Start()}finally{$probe.Stop()}
$plan=[ordered]@{origin=$origin;registeredAccountPreserved=$true;oldProcess=$ExpectedProcessId;newCoreSha256=$coreHash;newAdapterSha256=$adapterHash;adapter=$adapterDir;control=$controlOrigin;launchMode='direct-native-without-autostart';autostartChanged=$false;realBotConfiguredByAgent=$false}
if(-not $Apply){$plan|ConvertTo-Json;return}
$id=[guid]::NewGuid().ToString('N')
$output=Join-Path $root ('artifacts/telegram-control/ITR109-install/'+$id)
$backup=Join-Path $env:LOCALAPPDATA ('AInbox/backups/telegram-update-'+$id)
foreach($directory in @($output,$backup)){
    [void][IO.Directory]::CreateDirectory($directory)
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl=New-Object Security.AccessControl.DirectorySecurity;$acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
    $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
    Set-Acl -LiteralPath $directory -AclObject $acl
}
$result=[ordered]@{status='failed';stage='backup';backup=$backup;oldProcess=$ExpectedProcessId;oldStopped=$false;newCoreProcess=$null;newControlProcess=$null;restartCount=0;accountPreserved=$false;realTelegramCallsByAgent=0;nativeCalls=0;modelCalls=0;launchMode='direct-native-without-autostart';autostartChanged=$false;request='R028 / ITR108 permission; ITR111 install first, defer new autostart'}
function Save-State{$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $output ($Name+'.log'));if($LASTEXITCODE -ne 0){throw "$Name failed; inspect private evidence"}}
Push-Location $root
try{
    $database=Join-Path $app 'ainbox.sqlite3'
    Copy-Item -LiteralPath $InstalledExecutable -Destination (Join-Path $backup 'ainbox.previous.exe')
    if(Test-Path -LiteralPath (Join-Path $app 'ainbox.pdb')){Copy-Item -LiteralPath (Join-Path $app 'ainbox.pdb') -Destination (Join-Path $backup 'ainbox.previous.pdb')}
    Copy-Item -LiteralPath (Join-Path $app 'ui') -Destination (Join-Path $backup 'ui') -Recurse
    Phase onlineBackup {node scripts/backup-sqlite-deploy.cjs --backup $database (Join-Path $backup 'online.sqlite3')}
    $result.stage='prepare-adapter';Save-State
    [void][IO.Directory]::CreateDirectory($adapterDir)
    $installedAdapter=Join-Path $adapterDir 'ainbox-telegram.exe'
    Copy-Item -LiteralPath $adapter -Destination $installedAdapter
    if((Get-FileHash $installedAdapter).Hash -ne $adapterHash){throw 'Installed adapter differs'}
    # Provision through the verified staged core while the old core stays online.
    # Only public binding metadata is then copied beside the installed executable.
    $prepared=& ./scripts/prepare-telegram-control.ps1 -CoreExecutable $core -AdapterExecutable $installedAdapter -StateDirectory $stateDir -CoreOrigin $origin -ControlOrigin $controlOrigin -ExpectedCoreSha256 $coreHash -ExpectedAdapterSha256 $adapterHash -Apply
    $prepared|Set-Content (Join-Path $output 'preparation-public.json')
    $prepared=$prepared|ConvertFrom-Json
    if(-not $prepared.applied -or $prepared.autostartCreated -or $prepared.startedLauncherPid){throw 'Offline preparation incomplete or unexpected launcher; old core is still running'}
    [IO.File]::Copy($sourceBinding,(Join-Path $app 'telegram-control.json'),$false)
    $nativeArgs='--state-dir "'+$stateDir+'" serve'
    $adapterProcess=Start-Process -FilePath $installedAdapter -ArgumentList $nativeArgs -WorkingDirectory $adapterDir -WindowStyle Hidden -RedirectStandardOutput (Join-Path $output 'adapter.stdout.log') -RedirectStandardError (Join-Path $output 'adapter.stderr.log') -PassThru
    $result.newControlProcess=$adapterProcess.Id;Save-State
    $controlReady=$false
    $deadline=[datetime]::UtcNow.AddSeconds(20)
    do{
        $listener=Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5223 -State Listen -ErrorAction SilentlyContinue
        $adapterProcess.Refresh();if($adapterProcess.HasExited){throw 'Direct native adapter exited; old core remains online'}
        if($listener){$control=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listener.OwningProcess);if($control.ExecutablePath -cne $installedAdapter -or $control.ProcessId -ne $adapterProcess.Id){throw 'Control port belongs to another process'};$controlReady=$true;break}
        Start-Sleep -Milliseconds 100
    }while([datetime]::UtcNow -lt $deadline)
    if(-not $controlReady){throw 'Direct native adapter did not become ready; old core remains online'}
    $result.stage='stop-owned-core';Save-State
    $current=Get-CimInstance Win32_Process -Filter "ProcessId=$ExpectedProcessId"
    if(-not $current -or $current.ExecutablePath -cne $InstalledExecutable -or $current.CreationDate.ToUniversalTime().ToString('o') -cne $ExpectedProcessStart){throw 'Working process changed before stop'}
    $process=Get-Process -Id $ExpectedProcessId;$process.Kill();if(-not $process.WaitForExit(30000)){throw 'Owned core did not exit'}
    $result.oldStopped=$true;$result.restartCount=1;Save-State
    if(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 5220 -State Listen -ErrorAction SilentlyContinue){throw 'Port5220 was reacquired by another process; not stopped'}
    Phase finalBackup {node scripts/backup-sqlite-deploy.cjs --backup $database (Join-Path $backup 'pre-upgrade.sqlite3')}
    Phase frozenDatabaseCompare {node scripts/backup-sqlite-deploy.cjs --compare $database (Join-Path $backup 'pre-upgrade.sqlite3')}
    if((Get-FileHash $InstalledExecutable).Hash -ne $ExpectedInstalledSha256){throw 'Installed executable changed after stop; not overwritten'}
    $result.stage='copy-core-ui';Save-State
    Copy-Item -LiteralPath $core -Destination $InstalledExecutable -Force
    foreach($artifact in $verified.preservedCoreArtifacts|Where-Object {$_.leaf -eq 'ainbox.pdb'}){
        $source=Join-Path $verified.stagedCoreCandidate $artifact.leaf
        if((Get-FileHash -LiteralPath $source).Hash -ne $artifact.sha256){throw 'Verified core symbols changed'}
        Copy-Item -LiteralPath $source -Destination (Join-Path $app $artifact.leaf) -Force
    }
    foreach($asset in $uiAssets){
        $target=$asset.destination;[void][IO.Directory]::CreateDirectory((Split-Path -Parent $target))
        Copy-Item -LiteralPath $asset.source -Destination $target -Force
        if((Get-FileHash -LiteralPath $target).Hash -ne $asset.sha256){throw 'Installed UI asset differs'}
    }
    Phase databaseUntouched {node scripts/backup-sqlite-deploy.cjs --compare $database (Join-Path $backup 'pre-upgrade.sqlite3')}
    if((Get-FileHash $InstalledExecutable).Hash -ne $coreHash){throw 'Installed core differs'}
    $result.stage='start-core';Save-State
    $savedUi=@{present=Test-Path Env:AINBOX_UI_DIR;value=$env:AINBOX_UI_DIR}
    $savedLog=@{present=Test-Path Env:AINBOX_LOG_DIRECTORY;value=$env:AINBOX_LOG_DIRECTORY}
    try{
        $env:AINBOX_UI_DIR=Join-Path $app 'ui';$env:AINBOX_LOG_DIRECTORY=Join-Path $env:LOCALAPPDATA 'AInbox/logs/core'
        $started=Start-Process -FilePath $InstalledExecutable -ArgumentList @('serve-core','127.0.0.1:5220') -WorkingDirectory $app -WindowStyle Hidden -PassThru
    }finally{
        if($savedUi.present){$env:AINBOX_UI_DIR=$savedUi.value}else{Remove-Item Env:AINBOX_UI_DIR -ErrorAction SilentlyContinue}
        if($savedLog.present){$env:AINBOX_LOG_DIRECTORY=$savedLog.value}else{Remove-Item Env:AINBOX_LOG_DIRECTORY -ErrorAction SilentlyContinue}
    }
    $result.newCoreProcess=$started.Id;Save-State
    $deadline=[datetime]::UtcNow.AddSeconds(30);$ready=$false
    do{
        $started.Refresh();if($started.HasExited){throw 'New core exited; backup retained, no automatic fallback'}
        try{if((Invoke-RestMethod -Uri "$origin/health" -TimeoutSec 2).status -eq 'ok'){$ready=$true;break}}catch{}
        Start-Sleep -Milliseconds 100
    }while([datetime]::UtcNow -lt $deadline)
    if(-not $ready){throw 'Core readiness timeout; inspect evidence before recovery'}
    if((Invoke-RestMethod -Uri "$origin/admin/auth/status" -TimeoutSec 5).registered -ne $true){throw 'Existing owner account not visible; do not register another account'}
    Phase preservedOwner {node scripts/check-preserved-owner.cjs $database (Join-Path $backup 'pre-upgrade.sqlite3.manifest.json')}
    $result.accountPreserved=$true;$result.coreSha256=$coreHash;$result.adapterSha256=$adapterHash;$result.stage='completed';$result.status='passed';Save-State
    Write-Host 'Working update complete; account/password and migration history preserved. Bot not configured by agent.'
}catch{$result.error=$_.Exception.Message;Save-State;throw}
finally{Pop-Location;Write-Host "Installation evidence: $output"}
