param([Parameter(Mandatory=$true)][string]$PreviousEvidence)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$previous=(Resolve-Path -LiteralPath $PreviousEvidence).Path
if(-not $previous.StartsWith((Join-Path $root 'artifacts/telegram-control-verify')+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){throw 'Only prior owned verification evidence is accepted'}
$prior=Get-Content (Join-Path $previous 'receipt.json') -Raw|ConvertFrom-Json
foreach($name in @('ownedFmt','controlHttp','consumerRegression','clippy','workspace','build')){
    $phase=@($prior.phases|Where-Object {$_.name -eq $name});if($phase.Count -ne 1 -or $phase[0].exit -ne 0){throw "Required successful phase missing: $name"}
}
foreach($input in $prior.inputHashes){
    if($input.path -in @('scripts/prepare-telegram-control.ps1','tests/support/telegram_background.rs','tests/support/telegram_control_provisioning.rs')){continue}
    if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw "Previously verified input changed: $($input.path)"}
}
foreach($item in $prior.preservedCoreArtifacts){if((Get-FileHash (Join-Path $prior.stagedCoreCandidate $item.leaf)).Hash -ne $item.sha256){throw 'Verified core candidate changed'}}
foreach($item in $prior.preservedAdapterArtifacts){if((Get-FileHash (Join-Path $prior.stagedCandidate $item.leaf)).Hash -ne $item.sha256){throw 'Verified adapter candidate changed'}}
$output=Join-Path $root ('artifacts/telegram-control-direct-resume/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';previous=$previous;phases=@();reusedPhases=@('controlHttp','consumerRegression','workspace','build');stagedCoreCandidate=$prior.stagedCoreCandidate;preservedCoreArtifacts=$prior.preservedCoreArtifacts;stagedCandidate=$prior.stagedCandidate;preservedAdapterArtifacts=$prior.preservedAdapterArtifacts;workingCredentialStoreWrites=0;isolatedCredentialProbe=$true;realStartupChanged=$false;realTelegramCalls=0;installed=$false;launchMode='direct-native-without-autostart';session=$env:BOY_SCOUT_VERIFY_SESSION}
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_CORE_TEST_EXE','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=@{present=Test-Path "Env:$name";value=[Environment]::GetEnvironmentVariable($name)}}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $output ($Name+'.log'));$code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code";if($code -ne 0){throw "$Name failed"}}
Push-Location $root
try{
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_CORE_TEST_EXE=Join-Path $prior.stagedCoreCandidate 'ainbox.exe';$env:AINBOX_TELEGRAM_TEST_EXE=Join-Path $prior.stagedCandidate 'ainbox-telegram.exe'
    foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){Remove-Item "Env:$name" -ErrorAction SilentlyContinue}
    $tokens=$null;$errors=$null;[void][Management.Automation.Language.Parser]::ParseFile((Join-Path $root 'scripts/prepare-telegram-control.ps1'),[ref]$tokens,[ref]$errors)
    if($errors.Count){throw 'Preparation helper syntax failed'}
    Phase format {rustfmt --edition 2024 --check --config skip_children=true tests/support/telegram_control_provisioning.rs}
    $result.inputHashes=@(($prior.inputHashes.path+@('scripts/resume-telegram-direct.ps1'))|Sort-Object -Unique|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
    $result.inputHashes|ConvertTo-Json|Set-Content (Join-Path $output 'input-manifest.json')
    Phase directNative {cargo test --offline --locked --no-default-features --test telegram_consumer standalone_control_cli_links_os_credentials_and_serves_through_copied_core -- --ignored --nocapture}
    Phase clippy {cargo clippy --offline --locked --no-default-features -p ainbox --test telegram_consumer -- -D warnings}
    foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Direct native input changed'}}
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
