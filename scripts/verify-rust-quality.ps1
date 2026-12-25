param([switch]$FormatOwned,[switch]$ResolveDependencies,[switch]$InitializeBaseline,[string]$BaselineLock,[string]$ContinueVerifiedRun,[switch]$CompactDebug)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/rust-quality/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','CLIPPY_CONF_DIR','CARGO_INCREMENTAL','CARGO_PROFILE_DEV_DEBUG','CARGO_PROFILE_TEST_DEBUG')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();cleanup='not-started';installed=$false;workingRestarts=0;botCalls=0;modelCalls=0}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'));$code=$LASTEXITCODE
 $result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 $env:AINBOX_TEST_DATABASE_URL=$null;$env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null;$env:CLIPPY_CONF_DIR=$null
 if($CompactDebug){
  $env:CARGO_INCREMENTAL='0';$env:CARGO_PROFILE_DEV_DEBUG='1';$env:CARGO_PROFILE_TEST_DEBUG='1'
  $result['resourceSettings']=@{incremental=$false;devDebug=1;testDebug=1;debugAssertionsUnchanged=$true;testSelectionUnchanged=$true}
 }
 if($ContinueVerifiedRun){
  if($FormatOwned -or $ResolveDependencies -or $InitializeBaseline -or $BaselineLock){throw 'Continuation cannot format, resolve or replace baselines'}
  $checkpoint=(Resolve-Path -LiteralPath $ContinueVerifiedRun).Path
  if(-not $checkpoint.StartsWith((Join-Path $root 'artifacts/rust-quality')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only local Rust quality evidence can be continued'}
  $previous=Get-Content (Join-Path $checkpoint 'receipt.json') -Raw|ConvertFrom-Json
  $required=@('helperSyntax','fixtureSyntax','actualClippyFixtures','architecture','quality','fmt','clippy')
  foreach($name in $required){if(@($previous.phases|Where-Object {$_.name -eq $name -and $_.exit -eq 0}).Count -ne 1){throw 'Required successful checkpoint phase missing'}}
  if(@($previous.inputHashes).Count -lt 10){throw 'Incomplete checkpoint source hashes'}
  foreach($input in $previous.inputHashes){
   if($input.path -eq 'scripts/verify-rust-quality.ps1'){continue} # This dev runner now supports bounded continuation; no checked Rust/rules changed.
   if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -cne $input.sha256){throw 'Previously checked source changed; rerun applicable checks'}
  }
  if((Get-Content (Join-Path $checkpoint 'quality/quality.json') -Raw|ConvertFrom-Json).status -ne 'passed'){throw 'Successful quality report required'}
  $result['continuedFrom']=$checkpoint;$result['reusedPhases']=@($previous.phases|Where-Object {$_.exit -eq 0})
  $result['runnerUpdatedForContinuation']=$true
 }else{
 if($ResolveDependencies){
  Copy-Item Cargo.lock (Join-Path $output 'Cargo.before.lock')
  Phase resolve {cargo fetch}
 }
 if($BaselineLock){Phase lockPreservation {node scripts/rust-quality/check-lock.cjs $BaselineLock Cargo.lock (Join-Path $output 'lock-preservation.json')}}
 if($FormatOwned){Phase ownedFormat {rustfmt --edition 2024 --config skip_children=true tests/architecture.rs}}
 Phase helperSyntax {node --check scripts/check-rust-quality.cjs}
 Phase fixtureSyntax {node --check scripts/test-rust-quality.cjs}
 Phase actualClippyFixtures {node scripts/test-rust-quality.cjs (Join-Path $output 'fixtures')}
 Phase architecture {cargo test --offline --locked --test architecture -- --nocapture}
 if($InitializeBaseline){Phase quality {node scripts/check-rust-quality.cjs (Join-Path $output 'quality') --write-initial-baseline}}
  else{Phase quality {node scripts/check-rust-quality.cjs (Join-Path $output 'quality')}}
 }
 $inputs=@('Cargo.toml','Cargo.lock','arch-lint.toml','scripts/rust-quality/clippy.toml','scripts/rust-quality/baseline.json','scripts/rust-quality/check-lock.cjs','tests/architecture.rs','scripts/check-rust-quality.cjs','scripts/test-rust-quality.cjs','scripts/verify-rust-quality.ps1','scripts/ainbox-build-cache.ps1','scripts/verify-cache-low-space.ps1')
  $inputs+=@('crates/ainbox-domain/Cargo.toml','crates/ainbox-application/Cargo.toml')
  $inputs+=@(foreach($directory in @('src','tests','integrations/telegram/src','crates/ainbox-domain/src','crates/ainbox-application/src')){Get-ChildItem -LiteralPath $directory -Recurse -Filter *.rs -ErrorAction Stop|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')}})
 $inputs=@($inputs|Select-Object -Unique)
  $result.inputHashes=@(foreach($file in $inputs){@{path=$file;sha256=(Get-FileHash -LiteralPath $file).Hash}})
 if(-not $ContinueVerifiedRun){
  Phase fmt {cargo fmt --all -- --check}
  Phase clippy {cargo clippy --offline --workspace --all-targets --locked -- -D warnings}
 }
 Phase workspace {cargo test --offline --workspace --locked}
 Phase build {cargo build --offline --locked}
 $candidate=Join-Path $output 'candidate';[void][IO.Directory]::CreateDirectory($candidate)
 $result.candidate=@(foreach($leaf in @('ainbox.exe','ainbox.pdb')){
  $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf);$target=Join-Path $candidate $leaf
  $hash=(Get-FileHash -LiteralPath $source).Hash;[IO.File]::Copy($source,$target,$false)
  if((Get-FileHash -LiteralPath $target).Hash -cne $hash){throw 'Candidate hash changed'}
  @{path=$target;sha256=$hash}
 })
 Phase whitespace {git diff --check -- @inputs}
 foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -cne $input.sha256){throw 'Verification inputs changed'}}
 $result.status='passed-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  $result.cleanup='completed'
  Invoke-AInboxPostCheckCleanup -Name choices-target *>&1|ForEach-Object {
   if($_ -is [Management.Automation.WarningRecord]){$result.cleanup='deferred';$result.cleanupWarnings=@($result.cleanupWarnings)+$_.ToString()}
   Write-Host $_
  }
 }catch{$result.cleanup='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
 finally{
   foreach($name in $saved.Keys){
    # Untyped $null binds as an empty string here; NullString preserves absence.
    if($null -eq $saved[$name]){[Environment]::SetEnvironmentVariable($name,[NullString]::Value)}
    else{[Environment]::SetEnvironmentVariable($name,$saved[$name])}
   }
  Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"
 }
}
if($result.status -ne 'passed-not-installed'){throw 'Rust quality verification failed'}
$global:LASTEXITCODE=0
