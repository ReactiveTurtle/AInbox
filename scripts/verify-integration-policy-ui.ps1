param([Parameter(Mandatory=$true)][string]$PlaywrightModule, [switch]$FormatOwned)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $files = @('web/src/app/consumer-access.ts', 'web/src/app/consumer-access.html')
    if ($FormatOwned) {
        & node web/node_modules/prettier/bin/prettier.cjs --write @files
        if ($LASTEXITCODE -ne 0) { throw 'Owned Angular formatting failed.' }
    }
    & node web/node_modules/prettier/bin/prettier.cjs --check @files
    if ($LASTEXITCODE -ne 0) { throw 'Owned Angular format check failed.' }
    & node --check scripts/check-integration-policy-ui.cjs
    if ($LASTEXITCODE -ne 0) { throw 'Browser fixture syntax check failed.' }
    & npm.cmd --prefix web run build -- --output-path dist/integration-policy-verify
    if ($LASTEXITCODE -ne 0) { throw 'Staged Angular build failed.' }
    & node scripts/check-integration-policy-ui.cjs $PlaywrightModule
    if ($LASTEXITCODE -ne 0) { throw 'Policy Chrome/HTTP fixture failed (not a native backend test).' }
} finally { Pop-Location }
