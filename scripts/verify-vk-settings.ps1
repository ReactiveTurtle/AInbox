param([string]$PlaywrightModule)
# Invoke under boy-scout/scripts/invoke-verify.ps1; no nested verification lock.
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 build/test lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path $PSScriptRoot -Parent
$previous = $env:AINBOX_VK_BROWSER_PLAYWRIGHT
Push-Location $root
try {
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --workspace --all-targets --locked --target-dir artifacts/workspace-target -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Remove-Item Env:AINBOX_VK_BROWSER_PLAYWRIGHT -ErrorAction SilentlyContinue
    cargo test --workspace --locked --target-dir artifacts/workspace-target
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm.cmd --prefix web run format:check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm.cmd --prefix web run build -- --output-path dist/workspace-verify
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($PlaywrightModule) {
        $env:AINBOX_VK_BROWSER_PLAYWRIGHT = $PlaywrightModule
        cargo test --locked --target-dir artifacts/workspace-target --test vk_settings_http -- --nocapture
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        node scripts/check-workspace-ui.cjs $PlaywrightModule
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
} finally {
    $env:AINBOX_VK_BROWSER_PLAYWRIGHT = $previous
    Pop-Location
    Invoke-AInboxPostCheckCleanup -Name workspace-target
}
