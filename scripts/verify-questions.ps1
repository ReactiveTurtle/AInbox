param([switch]$FormatOwned)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/questions-verify/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=@('src/integrations.rs','src/integrations/events.rs','src/integrations/questions.rs','src/consumers.rs','src/sqlite/events.rs','src/sqlite/consumers.rs','src/sqlite/migrations.rs','src/sqlite/tests.rs','tests/questions_sqlite.rs','tests/integration_policy_sqlite.rs')
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();modelCalls=0;postgresOptIn=$false;installed=$false}
function Invoke-Phase([string]$Name,[scriptblock]$Command){
    & $Command *> (Join-Path $output ($Name+'.log'))
    $code=$LASTEXITCODE
    $result.phases+=@{name=$Name;exit=$code}
    Write-Host "$Name exit=$code"
    return $code
}
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
    $env:AINBOX_TEST_DATABASE_URL=$null
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS=$null
    if($FormatOwned){& rustfmt --edition 2024 --config skip_children=true @owned;if($LASTEXITCODE -ne 0){throw 'Owned formatting failed'}}
    if((Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true @owned}) -ne 0){throw 'Owned fmt failed'}
    [void](Invoke-Phase fullFmt {cargo fmt --all -- --check})
    if((Invoke-Phase clippy {cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings}) -ne 0){throw 'Default Clippy failed'}
    if((Invoke-Phase questions {cargo test --offline --locked --no-default-features --test questions_sqlite}) -ne 0){throw 'Questions HTTP/SQLite tests failed'}
    if((Invoke-Phase tests {cargo test --offline --workspace --locked --no-default-features}) -ne 0){throw 'Default workspace tests failed'}
    if((Invoke-Phase schema {node scripts/check-integration-schema.cjs}) -ne 0){throw 'Shared SQL diagnostic failed'}
    if((Invoke-Phase build {cargo build --offline --locked --no-default-features}) -ne 0){throw 'Candidate build failed'}
    $result.candidate=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
    $result.sha256=(Get-FileHash $result.candidate).Hash
    $result.status=if(@($result.phases|Where-Object {$_.name -eq 'fullFmt' -and $_.exit -ne 0}).Count){'checks-passed-with-format-baseline'}else{'passed'}
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -eq 'failed'){exit 1}
