# Uses only the existing dedicated ainbox_test profile after explicit user authorization.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previous = [Environment]::GetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', 'Process')
$code = 1
try {
    . (Join-Path $PSScriptRoot 'ainbox-database.ps1')
    $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    Push-Location $root
    try { & cargo test --locked --test choices_postgres -- --ignored; $code = $LASTEXITCODE }
    finally { Pop-Location }
} catch {
    Write-Host 'Dedicated AInbox choice check failed; connection details were not printed.'
} finally {
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', $previous, 'Process')
}
exit $code
