param()
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 build/test lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$todoGraph = Join-Path (Split-Path -Parent $root) 'boy-scout'
$oldTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
    Push-Location $root
    try {
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo clippy --workspace --all-targets --locked -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo test --workspace --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally { Pop-Location }
    Push-Location $todoGraph
    try {
        dotnet run --project tests/AInboxWorkflowSmoke/AInboxWorkflowSmoke.csproj -- (Join-Path $env:LOCALAPPDATA 'Temp/opencode')
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        dotnet build src/Modules/Inbox/Inbox.csproj
        exit $LASTEXITCODE
    } finally { Pop-Location }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
