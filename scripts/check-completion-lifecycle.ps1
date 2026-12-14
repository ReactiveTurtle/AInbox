param([switch]$AllowTestPrompts)

if (-not $AllowTestPrompts) { throw 'Explicitly authorize up to three short model calls in owned test sessions with -AllowTestPrompts.' }
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$names = @('AINBOX_OPENCODE_PASSWORD','AINBOX_TEST_DATABASE_URL','AINBOX_TEST_OPENCODE_URL','AINBOX_ALLOW_COMPLETION_MODEL_CALLS')
$previous = @{}
foreach ($name in $names) { $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
Push-Location $root
try {
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $null, 'Process') }
    $messages = & cargo test --locked --test completion_live --no-run --message-format=json
    if ($LASTEXITCODE -ne 0) { throw 'Completion E2E build failed; no model call was made.' }
    $executables = @($messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'completion_live' -and $_.profile.test -and $_.executable
    } | ForEach-Object { $_.executable })
    if ($executables.Count -ne 1) { throw 'No unique completion E2E executable.' }
    . (Join-Path $PSScriptRoot 'ainbox-database.ps1')
    $state = (& opencode debug paths state).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve OpenCode registration.' }
    $registration = Get-Content -LiteralPath (Join-Path $state 'service.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $server = (& opencode service status).Trim()
    if ($LASTEXITCODE -ne 0 -or $server -ne $registration.url -or -not $registration.password -or -not ([Uri]$server).IsLoopback) {
        throw 'OpenCode registration does not match the local running server.'
    }
    $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    $env:AINBOX_TEST_OPENCODE_URL = $server.TrimEnd('/')
    $env:AINBOX_OPENCODE_PASSWORD = [string]$registration.password
    $env:AINBOX_ALLOW_COMPLETION_MODEL_CALLS = '3'
    & $executables[0] --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Completion live E2E failed; no automatic retry/model fallback was attempted.' }
} finally {
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
    Pop-Location
}
