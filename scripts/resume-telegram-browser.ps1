param(
    [Parameter(Mandatory=$true)][string]$PreviousEvidence,
    [Parameter(Mandatory=$true)][string]$PlaywrightModule
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$previous=(Resolve-Path -LiteralPath $PreviousEvidence).Path
if(-not $previous.StartsWith((Join-Path $root 'artifacts/telegram-control-verify')+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw 'Only prior owned verification evidence is accepted'}
$prior=Get-Content (Join-Path $previous 'receipt.json') -Raw|ConvertFrom-Json
foreach($name in @('ownedFmt','uiFormatCheck','browserSyntax','angular','controlHttp','consumerRegression','clippy','workspace','build','nativeFixtureArtifact')){
    $phase=@($prior.phases|Where-Object {$_.name -eq $name})
    if($phase.Count -ne 1 -or $phase[0].exit -ne 0){throw "Required successful phase missing: $name"}
}
if(@($prior.phases|Where-Object {$_.name -eq 'browser' -and $_.exit -ne 0}).Count -ne 1){throw 'This command resumes a failed browser scenario, not arbitrary missing checks'}
foreach($input in $prior.inputHashes){
    if($input.path -eq 'scripts/check-telegram-channel.cjs'){continue} # diagnostic-only change, recorded anew below
    if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw "Verified application input changed; full applicable verification required: $($input.path)"}
}
$output=Join-Path $root ('artifacts/telegram-control-browser-resume/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';previous=$previous;reusedPhases=@('ownedFmt','uiFormatCheck','angular','controlHttp','consumerRegression','clippy','workspace','build');phases=@();workingInstallationTouched=$false;realTelegramCalls=0;credentialStoreWrites=0;session=$env:BOY_SCOUT_VERIFY_SESSION}
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){$saved[$name]=@{present=Test-Path "Env:$name";value=[Environment]::GetEnvironmentVariable($name)}}
function Phase([string]$Name,[scriptblock]$Action){
    & $Action *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){Remove-Item "Env:$name" -ErrorAction SilentlyContinue}
    $module=(Resolve-Path -LiteralPath $PlaywrightModule).Path
    $result.playwrightVersion=(Get-Content (Join-Path $module 'package.json') -Raw|ConvertFrom-Json).version
    $assets=Join-Path $root 'web/dist/telegram-verify/browser'
    if(-not (Test-Path -LiteralPath (Join-Path $assets 'index.html'))){throw 'Prior staged Angular assets are missing'}
    $result.uiAssetHashes=@(Get-ChildItem -LiteralPath $assets -File -Recurse|ForEach-Object {@{path=$_.FullName;sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
    $result.inputs=@(($prior.inputHashes.path+@('scripts/resume-telegram-browser.ps1'))|Sort-Object -Unique|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
    $result.inputs|ConvertTo-Json|Set-Content (Join-Path $output 'input-manifest.json')
    Phase syntax {node --check scripts/check-telegram-channel.cjs}
    # Cleanup intentionally removed the transient test executable, so rebuild only it;
    # do not rerun already-successful application quality/tests/Angular phases.
    Phase nativeFixtureArtifact {cargo test --offline --locked --no-default-features --test telegram_consumer --no-run --message-format=json}
    $artifacts=@(Get-Content (Join-Path $output 'nativeFixtureArtifact.log')|ForEach-Object {try{$item=$_|ConvertFrom-Json;if($item.reason -eq 'compiler-artifact' -and $item.target.name -eq 'telegram_consumer' -and $item.executable){$item.executable}}catch{}})
    if($artifacts.Count -ne 1){throw 'Expected one native fixture executable'}
    $env:AINBOX_TELEGRAM_BROWSER_TEST_EXE=$artifacts[0]
    Phase browser {node scripts/check-telegram-channel.cjs $module $assets (Join-Path $output 'browser')}
    foreach($input in ($result.inputs+$result.uiAssetHashes)){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Verified resumed input changed'}}
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
    try {Invoke-AInboxPostCheckCleanup -Name choices-target}
    finally{
        foreach($name in $saved.Keys){if($saved[$name].present){[Environment]::SetEnvironmentVariable($name,$saved[$name].value)}else{Remove-Item "Env:$name" -ErrorAction SilentlyContinue}}
        Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
    }
}
if($result.status -ne 'passed'){exit 1}
