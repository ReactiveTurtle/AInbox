param([string]$TargetDirectory = 'D:\Projects\boy-scout\artifacts\ainbox-log-maintenance-target')
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through boy-scout/scripts/invoke-verify.ps1.' }
Push-Location (Split-Path -Parent $PSScriptRoot)
$previous = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = $TargetDirectory
    # Formatting is scoped to the new files, never rewrite concurrent unrelated work.
    & rustfmt --edition 2024 src/service/logging.rs tests/service_logging_cli.rs
    if ($LASTEXITCODE) { throw 'logging rustfmt failed' }
    & cargo test --lib service::logging::tests
    if ($LASTEXITCODE) { throw 'logging unit tests failed' }
    & cargo test --locked --test service_logging_cli
    if ($LASTEXITCODE) { throw 'logging CLI smoke failed' }
    & cargo fmt --all -- --check
    if ($LASTEXITCODE) { throw 'AInbox fmt check failed' }
    & cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE) { throw 'logging clippy failed' }
    & cargo test --workspace --locked
    if ($LASTEXITCODE) { throw 'AInbox regression tests failed' }
    & cargo build --locked
    if ($LASTEXITCODE) { throw 'AInbox build failed' }
} finally {
    $env:CARGO_TARGET_DIR = $previous
    Pop-Location
}
