param([switch]$FormatOwned,[switch]$TargetedOnly)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/telegram-multi-device/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TELEGRAM_BROWSER_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('integrations/telegram/src/lib.rs','integrations/telegram/src/http.rs','integrations/telegram/src/hub.rs',
 'integrations/telegram/src/hub/store.rs','integrations/telegram/src/hub/transport.rs','integrations/telegram/src/relay.rs',
 'integrations/telegram/src/setup.rs','integrations/telegram/src/setup/hub_link.rs','integrations/telegram/src/main.rs',
 'tests/telegram_consumer.rs','tests/support/telegram_multi_device.rs')
$leaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$result=[ordered]@{status='failed';phases=@();preserved=@();inputHashes=@();installed=$false;realTelegramCalls=0;modelCalls=0;workingRestarts=0;targetedOnly=[bool]$TargetedOnly}
$ownArtifacts=$false
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($name in $saved.Keys|Where-Object {$_ -like 'AINBOX_*'}){[Environment]::SetEnvironmentVariable($name,$null)}
 foreach($leaf in $leaves){if(Test-Path (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw "Pre-existing adapter artifact: $leaf"}}
 $ownArtifacts=$true
 if($FormatOwned){Phase ownedFormat {rustfmt --edition 2024 --config skip_children=true @owned}}
 foreach($file in $owned){$result.inputHashes+=@{path=$file;sha256=(Get-FileHash -LiteralPath (Join-Path $root $file)).Hash}}
 Phase multiDevice {cargo test --offline --locked --test telegram_consumer multi_device -- --test-threads=1}
 if(-not $TargetedOnly){
  Phase questionFlow {cargo test --offline --locked --test telegram_consumer question_flow}
  Phase fmt {cargo fmt --all -- --check}
  Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
  Phase workspace {cargo test --offline --workspace --locked}
  Phase build {cargo build --offline --locked -p ainbox-telegram --bin ainbox-telegram}
  Phase cliHelp {
   & (Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox-telegram.exe') --help
   if($LASTEXITCODE -ne 0){throw 'CLI help failed'}
  }
 }
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -cne $input.sha256){throw 'Source changed during verification'}}
 Phase whitespace {git diff --check -- @owned}
 $result.status=if($TargetedOnly){'passed-targeted-not-installed'}else{'passed-not-installed'}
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
if($result.status -notin @('passed-targeted-not-installed','passed-not-installed')){throw 'Telegram multi-device verification failed'}
$global:LASTEXITCODE=0
