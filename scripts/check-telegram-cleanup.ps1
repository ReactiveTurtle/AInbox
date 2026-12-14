$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
. (Join-Path $PSScriptRoot 'ainbox-database.ps1')
$old = $env:AINBOX_TEST_DATABASE_URL
$oldTarget = $env:CARGO_TARGET_DIR
try {
    $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    $env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts/choices-target'
    Push-Location (Split-Path -Parent $PSScriptRoot)
    try {
        cargo test --locked --test telegram_cleanup -- --ignored --test-threads=1
        if ($LASTEXITCODE -ne 0) { throw 'Isolated processed-message cleanup pipeline failed.' }
        cargo test --locked --test delivery -- --ignored --test-threads=1
        if ($LASTEXITCODE -ne 0) { throw 'Existing isolated delivery pipeline failed.' }
        cargo test --locked --test text_workflow -- --ignored --test-threads=1
        if ($LASTEXITCODE -ne 0) { throw 'Existing isolated text workflow pipeline failed.' }
    } finally { Pop-Location }
} finally {
    $env:AINBOX_TEST_DATABASE_URL = $old
    $env:CARGO_TARGET_DIR = $oldTarget
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
