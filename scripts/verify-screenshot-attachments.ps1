param([switch]$FormatOwned, [switch]$Postgres)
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
        $files = @('src/screenshots.rs', 'src/postgres/screenshots.rs', 'src/postgres/delivery.rs',
            'src/service/telegram/screenshots.rs', 'src/service/telegram.rs', 'src/telegram_api.rs',
            'tests/screenshot_http.rs', 'tests/completion_attachments_postgres.rs')
        & rustfmt --edition 2024 --config skip_children=true $files
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    & cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Postgres) {
        # Opt-in only after explicit user consent. Own fixture, not a real bot/model.
        . (Join-Path $PSScriptRoot 'ainbox-database.ps1')
        $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
        & cargo test --locked --test completion_attachments_postgres -- --ignored --test-threads=1
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
} finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $previousTarget, 'Process')
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', $previousDatabase, 'Process')
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
