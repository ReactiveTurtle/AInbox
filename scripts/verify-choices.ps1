param([switch]$FormatOwned, [switch]$Postgres)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 build/test lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$previousTarget = [Environment]::GetEnvironmentVariable('CARGO_TARGET_DIR', 'Process')
$env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/choices-target'
Push-Location $root
try {
    if ($FormatOwned) {
        # Do not format unrelated work in this shared folder.
        $files = @('src/lib.rs', 'src/inbox.rs', 'src/choices.rs', 'src/service.rs',
            'src/service/choices.rs', 'src/service/http.rs', 'src/service/http/choices.rs',
            'src/service/http/openapi.rs', 'src/postgres.rs', 'src/postgres/choices.rs',
            'tests/inbox_http.rs', 'tests/choices_postgres.rs')
        & rustfmt --edition 2024 --config skip_children=true $files
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    & cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Postgres) { & (Join-Path $PSScriptRoot 'check-choices.ps1'); exit $LASTEXITCODE }
} finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $previousTarget, 'Process')
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
