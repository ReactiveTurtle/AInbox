$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Use the shared boy-scout/scripts/invoke-verify.ps1 with a unique SessionId.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$oldTarget = $env:CARGO_TARGET_DIR
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts/native-permission-target'
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --locked --lib service::native_permissions
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --workspace --all-targets --locked -- -D warnings
    exit $LASTEXITCODE
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name native-permission-target
}
