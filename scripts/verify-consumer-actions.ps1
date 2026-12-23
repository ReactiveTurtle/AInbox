param([switch]$FormatOwned,[switch]$CallbackBinding,[switch]$MinimumReply,[switch]$GlobalCompletion)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/consumer-actions/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS','AINBOX_TELEGRAM_TEST_EXE')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('src/consumers.rs','src/consumers/actions.rs','src/sqlite.rs','src/sqlite/actions.rs','src/sqlite/consumers.rs','src/sqlite/events.rs','src/sqlite/integrations.rs','src/sqlite/migrations.rs','src/sqlite/tests.rs','src/service/consumers.rs','src/service/http/consumers.rs','src/service/http/openapi.rs','tests/consumer_actions_sqlite.rs','tests/consumer_inbox_sqlite.rs','tests/questions_sqlite.rs','tests/telegram_consumer.rs','tests/role_registration_sqlite.rs','tests/workspace_sqlite.rs','tests/integration_policy_sqlite.rs','tests/owner_auth_runtime.rs','tests/support/telegram_continuous.rs','tests/support/telegram_control_management.rs','tests/support/telegram_management.rs')
$owned+=@('src/integrations.rs','src/integrations/actions.rs','src/service.rs','src/service/core.rs','src/service/integrations.rs','src/service/producer_actions.rs','tests/producer_callback_sqlite.rs')
$owned+=@('src/service/action_dispatch.rs','src/sqlite/action_dispatch.rs','tests/support/producer_dispatch.rs')
$owned+=@('integrations/telegram/src/lib.rs','integrations/telegram/src/http.rs','integrations/telegram/src/journal.rs','integrations/telegram/src/journal/replies.rs','integrations/telegram/src/replies.rs','integrations/telegram/src/setup.rs','integrations/telegram/src/manager.rs','integrations/telegram/src/control/management.rs','src/service/telegram_control.rs','src/service/telegram_control/wire.rs','tests/support/minimum_reply.rs')
$owned+=@('tests/support/telegram_test_delivery.rs')
$owned+=@('src/service/integration_admin.rs','src/service/http/integrations.rs','tests/integrations_sqlite.rs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;phases=@();nativeCalls=0;modelCalls=0;realTelegramCalls=0;realProducerCallbackCalls=0;installed=$false;credentialStoreWrites=0;scope='core-admission-status-only'}
if($CallbackBinding){$result.scope='core-admission-binding-and-fixture-dispatch'}
if($MinimumReply){$result.scope='minimum-telegram-reply-through-core-and-node-runtime'}
function Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;exit=$code}
    Write-Host "$Name exit=$code"
    if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_TEST_DATABASE_URL=$null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
    $env:AINBOX_TELEGRAM_TEST_EXE=$null
    if($FormatOwned){& rustfmt --edition 2024 --config skip_children=true @owned;if($LASTEXITCODE -ne 0){throw 'Owned formatting failed'}}
    $inputs=$owned+@('src/sqlite/consumer_entries.sql','migrations/sqlite/202612220002_consumer_actions.sql','migrations/sqlite/202612230001_completion_policy.sql','scripts/check-integration-schema.cjs','scripts/verify-consumer-actions.ps1','Cargo.toml','Cargo.lock')
    if($MinimumReply){$inputs+=@(Get-ChildItem integrations/opencode/src,integrations/opencode/tests -Recurse -File|ForEach-Object {[IO.Path]::GetRelativePath($root,$_.FullName).Replace('\','/')})}
    $result.inputHashes=@($inputs|ForEach-Object {@{path=$_;sha256=(Get-FileHash -LiteralPath $_).Hash}})
    Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}
    Phase schema {node scripts/check-integration-schema.cjs}
    if($MinimumReply){Phase plugin {npm.cmd --prefix integrations/opencode test}}
    if($GlobalCompletion){Phase completionPolicy {cargo test --offline --locked --no-default-features --test integration_policy_sqlite}}
    Phase clippy {cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings}
    Phase targeted {cargo test --offline --locked --no-default-features --test consumer_actions_sqlite}
    if($CallbackBinding){Phase callbackBinding {cargo test --offline --locked --no-default-features --test producer_callback_sqlite}}
    if($MinimumReply){Phase minimumReply {cargo test --offline --locked --no-default-features --test telegram_consumer minimum_reply:: -- --nocapture}}
    Phase workspace {cargo test --offline --workspace --locked --no-default-features}
    & cargo fmt --all -- --check *> (Join-Path $output 'fullFmt.log')
    $result.phases+=@{name='fullFmt';exit=$LASTEXITCODE}
    $result.fullFmtPassed=($LASTEXITCODE -eq 0)
    if(-not $result.fullFmtPassed){
        $known=@('src/postgres.rs','src/postgres/completion.rs','src/postgres/delivery.rs','src/postgres/screenshot_completion.rs','src/service/telegram.rs','src/service/telegram/anchored_screenshots.rs','src/service/telegram/screenshots.rs')
        $actual=@(Get-Content (Join-Path $output 'fullFmt.log')|Select-String '^Diff in (.+):\d+:$'|ForEach-Object {
            $full=$_.Matches[0].Groups[1].Value
            if($full.StartsWith('\\?\')){$full=$full.Substring(4)}
            [IO.Path]::GetRelativePath($root,$full).Replace('\','/')
        }|Sort-Object -Unique)
        if($actual.Count -eq 0 -or @($actual|Where-Object {$_ -notin $known}).Count){throw 'New full formatting failure outside known legacy baseline'}
        $result.formatBaselineFiles=$actual
    }
    Phase build {cargo build --offline --locked --no-default-features -p ainbox}
    foreach($input in $result.inputHashes){if((Get-FileHash -LiteralPath $input.path).Hash -ne $input.sha256){throw 'Verified input changed during checks'}}
    $result.status=if($result.fullFmtPassed){'passed'}else{'checks-passed-with-format-baseline'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -eq 'failed'){exit 1}
