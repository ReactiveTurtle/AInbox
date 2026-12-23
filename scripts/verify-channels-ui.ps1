param(
    [Parameter(Mandatory=$true)][string]$PlaywrightModule,
    [Parameter(Mandatory=$true)][string]$CoreFixtureDirectory
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$fixture=(Resolve-Path -LiteralPath $CoreFixtureDirectory).Path
if(-not $fixture.StartsWith((Join-Path $root 'artifacts')+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw 'Only a disposable core fixture under artifacts is allowed'}
$exe=Join-Path $fixture 'ainbox.exe'
if((Get-FileHash $exe).Hash -ne 'FBEE84BBDB0A46DE22503D264F6BFE1BED3C0CC5BCFFD1649D91F9F4E4836507'){throw 'Verified core fixture hash mismatch'}
if(@(Get-CimInstance Win32_Process -Filter "Name='ainbox.exe'" | Where-Object {$_.ExecutablePath -eq $exe}).Count){throw 'Fixture already running'}
$out=Join-Path $root ('artifacts/channels-ui/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($out)
$sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
$acl=New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true,$false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
Set-Acl -LiteralPath $out -AclObject $acl
$assets=Join-Path $root 'web/dist/channels-verify/browser'
$module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
$result=[ordered]@{status='failed';phases=@();installed=$false;rustChanged=$false}
$probe=$null;$probeStarted=$null
$savedUi=$env:AINBOX_UI_DIR
function Phase([string]$name,[scriptblock]$action){
    & $action *> (Join-Path $out ($name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$name;exit=$code}
    Write-Host "$name exit=$code"
    if($code -ne 0){throw "$name failed"}
}
Push-Location $root
try{
    Phase format {& ./web/node_modules/.bin/prettier.cmd --write web/src/app/app.ts web/src/app/app.html web/src/app/telegram-settings.ts web/src/app/telegram-settings.html}
    Phase formatCheck {npm.cmd --prefix web run format:check}
    foreach($file in @('scripts/check-local-access.cjs','scripts/check-workspace-ui.cjs','scripts/check-consumer-access.cjs','scripts/check-favicon.cjs','scripts/check-core-ui-runtime.cjs','scripts/check-sqlite-inbox-deployed.cjs')){
        node --check $file
        if($LASTEXITCODE -ne 0){throw 'Node syntax failed'}
    }
    Phase build {npm.cmd --prefix web run build -- --output-path dist/channels-verify}
    Phase workspace {node scripts/check-workspace-ui.cjs $module $assets --no-narrow}
    Phase consumers {node scripts/check-consumer-access.cjs $module ('--assets='+$assets)}
    Phase policies {node scripts/check-integration-policy-ui.cjs $module $assets}
    $env:AINBOX_UI_DIR=$assets
    $probe=Start-Process -FilePath $exe -ArgumentList @('serve-core','127.0.0.1:0') -WorkingDirectory $fixture -WindowStyle Hidden -RedirectStandardOutput (Join-Path $out 'core-stdout.log') -RedirectStandardError (Join-Path $out 'core-stderr.log') -PassThru
    $probeStarted=(Get-CimInstance Win32_Process -Filter ('ProcessId='+$probe.Id)).CreationDate.ToUniversalTime()
    $port=$null
    for($i=0;$i -lt 100;$i++){
        $probe.Refresh()
        if($probe.HasExited){throw 'Fixture core exited'}
        $listeners=@(Get-NetTCPConnection -State Listen -OwningProcess $probe.Id -ErrorAction SilentlyContinue)
        if($listeners.Count -eq 1){$port=$listeners[0].LocalPort;break}
        Start-Sleep -Milliseconds 100
    }
    if(-not $port){throw 'Fixture core listener timeout'}
    $origin='http://127.0.0.1:'+$port
    Phase realCoreChrome {node scripts/check-local-access.cjs $module $origin $exe --registry --channels}
    $result.assets=$assets
    $result.assetHashes=@(Get-ChildItem $assets -File -Recurse|ForEach-Object {@{relative=$_.FullName.Substring($assets.Length+1);sha256=(Get-FileHash $_.FullName).Hash}})
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
    $env:AINBOX_UI_DIR=$savedUi
    if($probe){
        $current=Get-CimInstance Win32_Process -Filter ('ProcessId='+$probe.Id) -ErrorAction SilentlyContinue
        if($current){
            if($current.ExecutablePath -ne $exe -or $current.CreationDate.ToUniversalTime() -ne $probeStarted){throw 'Fixture identity changed; not stopped'}
            Stop-Process -Id $probe.Id -ErrorAction Stop
            Wait-Process -Id $probe.Id -Timeout 10 -ErrorAction SilentlyContinue
        }
        $result.ownedProbeStopped=$true
    }
    Pop-Location
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $out 'receipt.json')
    Write-Host "Evidence: $out"
}
if($result.status -ne 'passed'){exit 1}
