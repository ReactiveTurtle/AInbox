param()
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ainbox-database.ps1')
$old = $env:AINBOX_TEST_DATABASE_URL
try {
    $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    cargo test --locked --test text_workflow -- --ignored --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Text workflow check failed' }
} finally { $env:AINBOX_TEST_DATABASE_URL = $old }
