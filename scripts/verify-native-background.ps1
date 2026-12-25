param([switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/native-background/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TELEGRAM_BACKGROUND_TEST_EXE','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('integrations/telegram/src/lib.rs','integrations/telegram/src/main.rs','integrations/telegram/src/server.rs','integrations/telegram/src/bin/ainbox-telegram-background.rs','tests/telegram_native_background.rs')
$adapterLeaves=@('ainbox-telegram.exe','ainbox-telegram-background.exe','ainbox_telegram.pdb','ainbox_telegram_background.pdb','ainbox-telegram.d','ainbox-telegram-background.d')
$outputsOwned=$false
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();workingInstallationTouched=$false;realStartupChanged=$false;modelCalls=0;realTelegramCalls=0;temporaryOwnOsCredential=$true;preserved=@()}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 $env:AINBOX_TEST_DATABASE_URL=$null;$env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null;$env:AINBOX_TELEGRAM_BACKGROUND_TEST_EXE=$null
 foreach($leaf in $adapterLeaves){if(Test-Path -LiteralPath (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw 'Pre-existing adapter build artifact preserved; inspect before running this verifier'}}
 $outputsOwned=$true
 if($FormatOwned){Phase formatOwned {rustfmt --edition 2024 --config skip_children=true @owned}}
 Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}
 $inputs=@($owned+@('integrations/telegram/Cargo.toml','Cargo.toml','Cargo.lock','scripts/verify-native-background.ps1')+@(Get-ChildItem integrations/telegram/src -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')}))|Sort-Object -Unique
 $result.inputHashes=@($inputs|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
 Phase clippy {cargo clippy --offline --locked --no-default-features -p ainbox-telegram --all-targets -- -D warnings}
 Phase hostClippy {cargo clippy --offline --locked --no-default-features -p ainbox --test telegram_native_background -- -D warnings}
 Phase packageTests {cargo test --offline --locked -p ainbox-telegram}
 Phase hostTests {cargo test --offline --locked --no-default-features --test telegram_native_background --test telegram_control_status}
 Phase build {cargo build --offline --locked -p ainbox-telegram --bins}
 $candidate=Join-Path $output 'candidate';[void][IO.Directory]::CreateDirectory($candidate)
 foreach($leaf in @('ainbox-telegram.exe','ainbox-telegram-background.exe','ainbox_telegram.pdb','ainbox_telegram_background.pdb','ainbox-telegram.pdb','ainbox-telegram-background.pdb')){
  $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
  if(Test-Path -LiteralPath $source){
   $hash=(Get-FileHash -LiteralPath $source).Hash;$destination=Join-Path $candidate $leaf
   [IO.File]::Copy($source,$destination,$false)
   if((Get-FileHash -LiteralPath $destination).Hash -cne $hash){throw 'Candidate hash mismatch'}
   $result.preserved+=@{path=$destination;sha256=$hash}
  }
 }
 $env:AINBOX_TELEGRAM_BACKGROUND_TEST_EXE=Join-Path $candidate 'ainbox-telegram-background.exe'
 Phase nativeProcess {cargo test --offline --locked --no-default-features --test telegram_native_background native_gui_host -- --ignored --nocapture}
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -cne $input.sha256){throw 'Input changed during verification'}}
 $result.status='passed-not-installed';$result.candidate=$candidate
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  if($outputsOwned){
   Assert-AInboxCacheIdle $env:CARGO_TARGET_DIR
   $candidate=Join-Path $output 'candidate';[void][IO.Directory]::CreateDirectory($candidate)
   foreach($leaf in $adapterLeaves){
    $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
    if(-not (Test-Path -LiteralPath $source)){continue}
    Assert-AInboxCachePath $source
    $hash=(Get-FileHash -LiteralPath $source).Hash;$destination=Join-Path $candidate $leaf
    if(Test-Path -LiteralPath $destination){if((Get-FileHash -LiteralPath $destination).Hash -cne $hash){throw 'Generated adapter changed since preservation; cache retained'}}
    else{[IO.File]::Copy($source,$destination,$false)}
    if((Get-FileHash -LiteralPath $destination).Hash -cne $hash){throw 'Adapter preservation failed; cache retained'}
    if($destination -notin @($result.preserved.path)){$result.preserved+=@{path=$destination;sha256=$hash}}
    [IO.File]::Delete($source)
   }
  }
 }catch{$result.status='failed';$result.preservationError=$_.Exception.Message;Write-Warning $_.Exception.Message}
 try{Invoke-AInboxPostCheckCleanup -Name choices-target}
 finally{
  foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed-not-installed'){exit 1}
