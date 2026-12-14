param()
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'ainbox-database.ps1')
$old=$env:AINBOX_TEST_DATABASE_URL
try {
 $env:AINBOX_TEST_DATABASE_URL=Get-AInboxDatabaseConnection -TestDatabase
 Push-Location (Split-Path $PSScriptRoot)
 try {cargo test --locked --test delivery -- --ignored; if($LASTEXITCODE -ne 0){throw 'Check failed'}}
 finally {Pop-Location}
} finally {$env:AINBOX_TEST_DATABASE_URL=$old}
