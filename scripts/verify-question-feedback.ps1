param([switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/question-feedback/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$owned=@('integrations/telegram/src/lib.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/journal/questions.rs',
 'integrations/telegram/src/journal/question_notices.rs','integrations/telegram/src/replies.rs','integrations/telegram/src/questions/draft.rs',
 'integrations/telegram/src/questions/draft_tests.rs','tests/telegram_consumer.rs','tests/support/telegram_questions.rs','tests/support/telegram_test_delivery.rs')
$leaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$result=[ordered]@{status='failed';installed=$false;realTelegramCalls=0;modelCalls=0;workingCredentialStoreWrites=0;phases=@();preserved=@()}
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
 Phase adapterUnit {cargo test --offline --locked -p ainbox-telegram}
 Phase questionFlow {cargo test --offline --locked --test telegram_consumer question_flow}
 Phase nodeTargeted {node --test integrations/opencode/tests/question-bridge.test.mjs integrations/opencode/tests/completion-source.test.mjs}
 Phase nodeAll {npm.cmd --prefix integrations/opencode test}
 Phase fmt {cargo fmt --all -- --check}
 Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
 Phase workspace {cargo test --offline --workspace --locked}
 Phase build {cargo build --offline --locked -p ainbox -p ainbox-telegram --bin ainbox --bin ainbox-telegram}
 Phase whitespace {git diff --check -- @owned integrations/opencode/src/question-bridge.mjs integrations/opencode/tests/question-bridge.test.mjs}
 $result.status='passed-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  if($ownArtifacts){
   foreach($leaf in $leaves){
    $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
    if(Test-Path -LiteralPath $source){
     $destination=Join-Path $output ('candidate/'+$leaf);[void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination))
     $hash=(Get-FileHash -LiteralPath $source).Hash;[IO.File]::Copy($source,$destination,$false)
     if((Get-FileHash -LiteralPath $destination).Hash -cne $hash -or (Get-FileHash -LiteralPath $source).Hash -cne $hash){throw 'Preservation changed'}
     $result.preserved+=@{path=$destination;sha256=$hash};[IO.File]::Delete($source)
    }
   }
  }
 }catch{$result.status='failed';$result.preservationError=$_.Exception.Message}
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed-not-installed'){exit 1}
