param()
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$output=Join-Path $root ('artifacts/legacy-child-completions/'+[Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR','AINBOX_TEST_DATABASE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$result=[ordered]@{status='failed';session=$env:BOY_SCOUT_VERIFY_SESSION;started=[datetimeoffset]::UtcNow.ToString('o');phases=@();modelCalls=0;postgresOptIn=$false}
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
    if((Invoke-Phase vendorPatch {& ./scripts/check-sqlx-core-patch.ps1}) -ne 0){throw 'Vendor provenance/feature graph check failed'}
    if((Invoke-Phase ownedFmt {rustfmt --edition 2024 --check --config skip_children=true src/opencode/observation.rs tests/opencode_http.rs}) -ne 0){throw 'Owned fmt failed'}
    [void](Invoke-Phase fullFmt {cargo fmt --all -- --check})
    if((Invoke-Phase clippy {cargo clippy --offline --workspace --all-targets --locked --features legacy-postgres -- -D warnings}) -ne 0){throw 'Legacy Clippy failed; inspect log before changing unrelated code'}
    if((Invoke-Phase tests {cargo test --offline --workspace --locked --features legacy-postgres}) -ne 0){throw 'Legacy tests failed'}
    if((Invoke-Phase build {cargo build --offline --locked --features legacy-postgres}) -ne 0){throw 'Legacy candidate build failed'}
    $candidate=Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox.exe'
    $result.candidate=$candidate
    $result.sha256=(Get-FileHash $candidate).Hash
    $result.status='passed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
    foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name choices-target
    $result.finished=[datetimeoffset]::UtcNow.ToString('o')
    $result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $output 'receipt.json')
    Write-Host "Evidence: $output"
}
if($result.status -ne 'passed'){exit 1}
