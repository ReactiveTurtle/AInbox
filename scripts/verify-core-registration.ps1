param([switch]$FormatOwned, [switch]$FormatOnly)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$oldTarget = $env:CARGO_TARGET_DIR
$owned = @('src/integrations.rs','src/service/integrations.rs','src/sqlite/integrations.rs',
    'src/service/core.rs','src/service/http/integrations.rs','src/service/http/openapi.rs',
    'src/service/http.rs','src/service/cli.rs','src/main.rs','src/lib.rs','src/service.rs',
    'src/sqlite.rs','src/sqlite/tests.rs','src/sqlite/inbox.rs','src/sqlite/events.rs',
    'src/integrations/events.rs','tests/integration_events_sqlite.rs',
    'tests/integrations_sqlite.rs','tests/core_runtime.rs','src/consumers.rs',
    'src/service/consumers.rs','src/sqlite/consumers.rs','src/service/http/consumers.rs',
    'tests/consumer_inbox_sqlite.rs','src/service/consumer_admin.rs','src/service/admin.rs',
    'tests/consumer_admin_sqlite.rs')
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
    Push-Location $root
    try {
        if ($FormatOwned) {
            & rustfmt --edition 2024 --config skip_children=true @owned
            if ($LASTEXITCODE -ne 0) { throw 'Core source formatting failed.' }
        }
        & rustfmt --edition 2024 --check --config skip_children=true @owned
        if ($LASTEXITCODE -ne 0) { throw 'Core source formatting check failed.' }
        if (-not $FormatOnly) {
            # Run this branch only after the recorded security blocker has been resolved.
            cargo fmt --all -- --check
            if ($LASTEXITCODE -ne 0) { throw 'Whole-project formatting failed.' }
            cargo clippy --workspace --all-targets --locked -- -D warnings
            if ($LASTEXITCODE -ne 0) { throw 'Clippy failed.' }
            cargo test --workspace --locked
            if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
        }
    } finally { Pop-Location }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
