param([switch]$FormatOwned)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$oldTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts/choices-target'
    Push-Location (Split-Path -Parent $PSScriptRoot)
    try {
        if ($FormatOwned) {
            rustfmt --edition 2024 --config skip_children=true src/sqlite.rs src/sqlite/inbox.rs src/sqlite/choices.rs src/sqlite/text_requests.rs src/sqlite/tests.rs tests/inbox_sqlite.rs
            if ($LASTEXITCODE -ne 0) { throw 'SQLite adapter formatting failed.' }
        }
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw 'Rust formatting failed.' }
        cargo clippy --workspace --all-targets --locked -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw 'Rust static analysis failed.' }
        cargo test --workspace --locked
        if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed.' }
    } finally { Pop-Location }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Invoke-AInboxPostCheckCleanup -Name choices-target
}
