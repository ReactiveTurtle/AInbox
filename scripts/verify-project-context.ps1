param([switch]$FormatOwned,[switch]$BackendOnly,[switch]$TargetedOnly,[string]$ContinueBackendFrom)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if($BackendOnly -and $TargetedOnly){throw 'Choose BackendOnly OR TargetedOnly'}
if($BackendOnly -and $ContinueBackendFrom){throw 'Backend-only continuation would perform no new scenario'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$out=Join-Path $root ('artifacts/telegram-project-context/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($out)
$saved=@{};foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','CARGO_INCREMENTAL','CARGO_PROFILE_DEV_DEBUG','CARGO_PROFILE_TEST_DEBUG')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$rust=@('src/integrations.rs','src/integrations/project_context.rs','src/integrations/events.rs','src/consumers.rs','src/sqlite/events.rs','src/sqlite/consumers.rs','src/sqlite/consumers/projection.rs','src/sqlite/migrations.rs','src/sqlite/migrations/catalog.rs','src/sqlite/migrations/project_context_tests.rs','tests/project_context_sqlite.rs')
$rust+=@('src/sqlite/events/active.rs','integrations/telegram/src/lib.rs','integrations/telegram/src/entry.rs','integrations/telegram/src/presentation.rs','integrations/telegram/src/http.rs','integrations/telegram/src/http/projection.rs','integrations/telegram/src/questions/draft.rs','integrations/telegram/src/questions/draft_tests.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/journal/questions.rs','integrations/telegram/src/journal/question_notices.rs','tests/telegram_consumer.rs','tests/support/minimum_reply.rs','tests/support/telegram_questions.rs','tests/support/telegram_project_context.rs','tests/support/telegram_question_fixture.rs','tests/support/telegram_fixture_time.rs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;backendOnly=[bool]$BackendOnly;targetedOnly=[bool]$TargetedOnly;phases=@();cleanup='not-started';installed=$false;workingRestarts=0;nativeWrites=0;botCalls=0}
function Phase([string]$Name,[scriptblock]$Action){& $Action *> (Join-Path $out ($Name+'.log'));$code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code";if($code -ne 0){throw "$Name failed"}}
Push-Location $root
try{
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target';$env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 $env:AINBOX_TEST_DATABASE_URL=$null;$env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
 $env:CARGO_INCREMENTAL='0';$env:CARGO_PROFILE_DEV_DEBUG='1';$env:CARGO_PROFILE_TEST_DEBUG='1'
 if($FormatOwned){Phase ownedFormat {rustfmt --edition 2024 --config skip_children=true @rust}}
 $inputs=@($rust+'src/sqlite/consumer_entries.sql'+'migrations/sqlite/202612240001_project_context.sql'+'scripts/check-integration-schema.cjs'+'scripts/verify-project-context.ps1'+'scripts/rust-quality/baseline.json')
 foreach($directory in @('integrations/opencode/src','integrations/opencode/tests')){
  $inputs+=@(Get-ChildItem -LiteralPath $directory -Recurse -File|Where-Object {$_.Extension -in @('.mjs','.tsx')}|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')})
 }
 $result.inputHashes=@(foreach($file in $inputs){@{path=$file;sha256=(Get-FileHash -LiteralPath $file).Hash}})
 $old=Get-Content 'artifacts/telegram-project-context/pre-r053-migrations.json' -Raw|ConvertFrom-Json
 foreach($file in $old){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Historical migration bytes changed'}}
 $result['historicalMigrationHashesPreserved']=@($old).Count
 $reuseRuntime=$false;$reuseSource=$false
 if($ContinueBackendFrom){
  $previousPath=(Resolve-Path -LiteralPath $ContinueBackendFrom).Path
  if(-not $previousPath.StartsWith((Join-Path $root 'artifacts/telegram-project-context')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only local project-context evidence can be reused'}
  $previous=Get-Content (Join-Path $previousPath 'receipt.json') -Raw|ConvertFrom-Json
  $previousPhases=@($previous.phases)+@($previous.reusedBackendPhases)+@($previous.reusedScenarioPhases)
  foreach($name in @('projectHttp','migration','consumerRegression','sharedSql')){if(@($previousPhases|Where-Object {$_.name -eq $name -and $_.exit -eq 0}).Count -ne 1){throw 'A successful backend phase is missing'}}
  $backend=@($inputs|Where-Object {$_.StartsWith('src/') -or $_ -eq 'tests/project_context_sqlite.rs' -or $_.StartsWith('migrations/') -or $_ -eq 'scripts/check-integration-schema.cjs'})
  foreach($file in $backend){
   $hash=@($previous.inputHashes|Where-Object {$_.path -eq $file})
   if($hash.Count -ne 1 -or (Get-FileHash -LiteralPath $file).Hash -cne $hash[0].sha256){throw 'Checked backend input changed; rerun its applicable tests'}
  }
  $result['reusedBackendFrom']=$previousPath;$result['reusedBackendPhases']=@($previousPhases|Where-Object {$_.name -in @('projectHttp','migration','consumerRegression','sharedSql')})
  $hasRuntime=$true
  foreach($name in @('adapterPresentation','projectQuestionFlow','questionRegression')){if(@($previousPhases|Where-Object {$_.name -eq $name -and $_.exit -eq 0}).Count -ne 1){$hasRuntime=$false}}
  if($hasRuntime){
   foreach($file in $previous.inputHashes){
    if($file.path -in @('scripts/verify-project-context.ps1','scripts/rust-quality/baseline.json')){continue} # Dev runner/policy are checked by the new general gate, not runtime behavior.
    if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Checked scenario input changed; rerun its applicable tests'}
   }
   $reuseRuntime=$true;$result['reusedScenarioFrom']=$previousPath
   $result['reusedScenarioPhases']=@($previousPhases|Where-Object {$_.name -in @('adapterPresentation','projectQuestionFlow','questionRegression')})
  }
  if(@($previous.phases|Where-Object {$_.name -eq 'sourceWorkspace' -and $_.exit -eq 0}).Count -eq 1){
   $sourceInputs=@($previous.inputHashes|Where-Object {$_.path.StartsWith('integrations/opencode/src/') -or $_.path.StartsWith('integrations/opencode/tests/')})
   if($sourceInputs.Count -lt 10){throw 'Incomplete source workspace hashes'}
   foreach($file in $sourceInputs){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Previously checked source workspace changed'}}
   $reuseSource=$true;$result['reusedSourceFrom']=$previousPath;$result['reusedSourcePhases']=@($previous.phases|Where-Object {$_.name -eq 'sourceWorkspace'})
  }
 }else{
  Phase projectHttp {cargo test --offline --locked --test project_context_sqlite}
  Phase migration {cargo test --offline --locked --lib project_context}
  Phase consumerRegression {cargo test --offline --locked --test questions_sqlite --test consumer_inbox_sqlite}
  Phase sharedSql {node scripts/check-integration-schema.cjs}
 }
 if(-not $BackendOnly -and -not $reuseRuntime){
  Phase adapterPresentation {cargo test --offline --locked -p ainbox-telegram --lib presentation}
  Phase projectQuestionFlow {cargo test --offline --locked --test telegram_consumer project_context::}
  Phase questionRegression {cargo test --offline --locked --test telegram_consumer question_flow::}
 }
 if(-not $BackendOnly -and -not $TargetedOnly){
  if(-not $reuseSource){Phase sourceWorkspace {npm.cmd --prefix integrations/opencode test}}
  Phase adapterUpgradeRegression {cargo test --offline --locked --test telegram_consumer test_delivery::v2_to_v3_test_receipt_migration_is_binding_checked_and_preserves_delivery}
  Phase rustQuality {& ./scripts/verify-rust-quality.ps1 -CompactDebug}
 }
 Phase whitespace {git diff --check -- @rust src/sqlite/consumer_entries.sql migrations/sqlite/202612240001_project_context.sql}
 foreach($file in $result.inputHashes){if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Source changed during verification'}}
 $result.status=if($BackendOnly){'passed-backend-only-not-installed'}elseif($TargetedOnly){'passed-targeted-not-installed'}else{'passed-not-installed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{
 try{
  $result.cleanup='completed'
  Invoke-AInboxPostCheckCleanup -Name choices-target *>&1|ForEach-Object {
   if($_ -is [Management.Automation.WarningRecord]){$result.cleanup='deferred';$result.cleanupWarnings=@($result.cleanupWarnings)+$_.ToString()}
   Write-Host $_
  }
 }catch{$result.cleanup='failed';$result.cleanupError=$_.Exception.Message;$result.status='failed'}
 finally{foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])};Pop-Location;$result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $out 'receipt.json');Write-Host "Evidence: $out"}
}
if($result.status -notin @('passed-backend-only-not-installed','passed-targeted-not-installed','passed-not-installed')){throw 'Project context verification failed'}
$global:LASTEXITCODE=0
