param([string]$PlaywrightModule, [switch]$FormatOwned)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    & node --check scripts/check-consumer-access.cjs
    if ($LASTEXITCODE -ne 0) { throw 'Browser scenario syntax check failed.' }
    & node --check scripts/check-consumer-create.cjs
    if ($LASTEXITCODE -ne 0) { throw 'Creation diagnostic syntax check failed.' }
    foreach ($file in @('open-settings.ps1', 'verify-consumer-access.ps1')) {
        $tokens = $null
        $errors = $null
        [void][Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $file), [ref]$tokens, [ref]$errors)
        if ($errors.Count -ne 0) { throw "PowerShell syntax check failed: $file" }
    }
    & (Join-Path $PSScriptRoot 'verify-core-registration.ps1') -FormatOnly -FormatOwned:$FormatOwned
    if ($LASTEXITCODE -ne 0) { throw 'Owned Rust formatting failed. No Cargo verification was run.' }
    & node scripts/check-integration-schema.cjs
    if ($LASTEXITCODE -ne 0) { throw 'Independent integration schema diagnostic failed.' }
    & node scripts/check-consumer-create.cjs
    if ($LASTEXITCODE -ne 0) { throw 'Independent SQL/HTTP creation diagnostic failed; not a Rust runtime check.' }
    $files = @('web/src/app/consumer-access.ts', 'web/src/app/consumer-access.html', 'web/src/app/consumer-access.scss', 'web/src/main.ts', 'web/src/app/app.html')
    if ($FormatOwned) {
        & node web/node_modules/prettier/bin/prettier.cjs --write @files
        if ($LASTEXITCODE -ne 0) { throw 'Owned Angular formatting failed.' }
    }
    & npm.cmd --prefix web run format:check
    if ($LASTEXITCODE -ne 0) { throw 'Angular formatting check failed.' }
    & npm.cmd --prefix web run build -- --output-path dist/consumer-access-verify
    if ($LASTEXITCODE -ne 0) { throw 'Staged Angular build failed.' }
    if ($PlaywrightModule) {
        & node scripts/check-consumer-access.cjs $PlaywrightModule
        if ($LASTEXITCODE -ne 0) { throw 'Consumer screen Chrome/HTTP-fixture verification failed.' }
    }
} finally { Pop-Location }
