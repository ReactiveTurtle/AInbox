param([string]$PlaywrightModule)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ainbox-database.ps1')
$root = Split-Path -Parent $PSScriptRoot
# Dedicated test DB only; DSN never printed or passed as an argument.
$previous = $env:AINBOX_TEST_DATABASE_URL
$previousBrowser = $env:AINBOX_BROWSER_PLAYWRIGHT
try {
    $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    if ($PlaywrightModule) { $env:AINBOX_BROWSER_PLAYWRIGHT = $PlaywrightModule } else { Remove-Item Env:AINBOX_BROWSER_PLAYWRIGHT -ErrorAction SilentlyContinue }
    Push-Location $root
    try {
        cargo test --locked --test telegram_postgres -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw 'Isolated Telegram settings check failed; no real Telegram/OpenCode calls were authorized.' }
    } finally { Pop-Location }
} finally {
    $env:AINBOX_TEST_DATABASE_URL = $previous
    $env:AINBOX_BROWSER_PLAYWRIGHT = $previousBrowser
}
