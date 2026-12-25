param([switch]$FormatOwned)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through boy-scout/scripts/invoke-verify.ps1 with a unique SessionId.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$previousTarget = [Environment]::GetEnvironmentVariable('CARGO_TARGET_DIR', 'Process')
$previousDatabase = [Environment]::GetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', 'Process')
$env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
Push-Location $root
try {
    if ($FormatOwned) {
        $files = @('src/screenshots.rs', 'src/telegram_api.rs', 'tests/screenshot_http.rs')
        & rustfmt --edition 2024 --config skip_children=true $files
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    & cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $previousTarget, 'Process')
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', $previousDatabase, 'Process')
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
