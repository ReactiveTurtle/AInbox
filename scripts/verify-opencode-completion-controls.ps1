param([Parameter(Mandatory=$true)][string]$PlaywrightModule)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/completion-controls/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$result=[ordered]@{status='failed';phases=@();workingChanges=$false;realTelegramCalls=0;modelCalls=0}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($name in @('AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){[Environment]::SetEnvironmentVariable($name,$null)}
 Phase migrationHistory {git diff --exit-code -- migrations src/sqlite/migrations.rs}
 Phase ownedFormat {rustfmt --edition 2024 --config skip_children=true src/integrations.rs src/service/integrations.rs src/service/integration_admin.rs src/service/http/integrations.rs src/service/http/openapi.rs src/sqlite/integrations.rs tests/integration_policy_sqlite.rs tests/integrations_sqlite.rs}
 Phase fmt {cargo fmt --all -- --check}
 Phase schema {node scripts/check-integration-schema.cjs}
 Phase targeted {cargo test --offline --locked --test integration_policy_sqlite --test integrations_sqlite}
 Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
 Phase workspace {cargo test --offline --workspace --locked}
 Phase build {cargo build --offline --locked -p ainbox}
 Phase uiFormat {& ./web/node_modules/.bin/prettier.cmd --check web/src/app/consumer-access.ts web/src/app/consumer-access.html}
 Phase uiBuild {npm.cmd --prefix web run build -- --output-path dist/completion-controls-verify}
 $fixtures=@(Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR 'debug/deps') -Filter 'telegram_consumer-*.exe' -File)
 if($fixtures.Count -ne 1){throw 'Expected one freshly built disposable browser test executable'}
 $env:AINBOX_TELEGRAM_BROWSER_TEST_EXE=$fixtures[0].FullName
 Phase chrome {node scripts/check-telegram-channel.cjs $PlaywrightModule (Join-Path $root 'web/dist/completion-controls-verify/browser') (Join-Path $output 'chrome')}
 $result.status='passed-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed-not-installed'){exit 1}
