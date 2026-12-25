param([switch]$ExpectRegression,[switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/telegram-identity/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('integrations/telegram/src/http.rs','integrations/telegram/src/http/identity_tests.rs',
 'integrations/telegram/src/lib.rs','integrations/telegram/src/journal.rs',
 'integrations/telegram/src/journal/question_cleanup.rs','integrations/telegram/src/journal/question_notices.rs',
 'integrations/telegram/src/journal/questions.rs','integrations/telegram/src/replies.rs','integrations/telegram/src/runner.rs',
 'tests/telegram_consumer.rs','tests/support/telegram_questions.rs','tests/support/telegram_test_delivery.rs')
$leaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$result=[ordered]@{status='failed';phases=@();preserved=@();installed=$false;realTelegramCalls=0;modelCalls=0}
$ownArtifacts=$false
function Phase([string]$PhaseName,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($PhaseName+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$PhaseName;exit=$code};Write-Host "$PhaseName exit=$code"
 if($code -ne 0){throw "$PhaseName failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($name in $saved.Keys|Where-Object {$_ -like 'AINBOX_*'}){[Environment]::SetEnvironmentVariable($name,$null)}
 foreach($leaf in $leaves){if(Test-Path (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw "Pre-existing adapter artifact: $leaf"}}
 $ownArtifacts=$true
 if($FormatOwned){Phase ownedFormat {rustfmt --edition 2024 --config skip_children=true @owned}}
 if($ExpectRegression){
  cargo test --offline --locked -p ainbox-telegram --lib identity_tests *> (Join-Path $output 'regression.log')
  $code=$LASTEXITCODE;$result.phases+=@{name='regression';exit=$code}
  $text=Get-Content (Join-Path $output 'regression.log') -Raw
  if($code -eq 0 -or $text -notmatch 'left: Err\(Unauthorized\)' -or $text -notmatch 'right: Err\(Unavailable\)' -or $text -notmatch '2 passed; 1 failed'){throw 'Expected precise getMe server-error regression not reproduced'}
  $result.status='regression-reproduced-not-fixed'
 }else{
  Phase identity {cargo test --offline --locked -p ainbox-telegram --lib identity_tests}
  Phase questionFlow {cargo test --offline --locked --test telegram_consumer question_flow}
  Phase fmt {cargo fmt --all -- --check}
  Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
  Phase workspace {cargo test --offline --workspace --locked}
  Phase build {cargo build --offline --locked -p ainbox-telegram --bin ainbox-telegram}
  Phase whitespace {git diff --check -- @owned}
  $result.status='passed-not-installed'
 }
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  if($ownArtifacts){foreach($leaf in $leaves){
   $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
   if(Test-Path -LiteralPath $source){
    $destination=Join-Path $output ('candidate/'+$leaf);[void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination))
    $hash=(Get-FileHash -LiteralPath $source).Hash;[IO.File]::Copy($source,$destination,$false)
    if((Get-FileHash -LiteralPath $destination).Hash -cne $hash){throw 'Candidate preservation changed bytes'}
    $result.preserved+=@{path=$destination;sha256=$hash};[IO.File]::Delete($source)
   }
  }}
 }catch{$result.status='failed';$result.preservationError=$_.Exception.Message}
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -notin @('regression-reproduced-not-fixed','passed-not-installed')){throw 'Telegram identity verification failed'}
$global:LASTEXITCODE=0
