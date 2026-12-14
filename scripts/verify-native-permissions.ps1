param([switch]$Postgres, [switch]$Native, [switch]$SharedOpenCode, [string]$TodoGraphDirectory)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 build/test lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$oldTarget = $env:CARGO_TARGET_DIR
$oldDatabase = $env:AINBOX_TEST_DATABASE_URL
$oldNativeUrl = $env:AINBOX_NATIVE_FIXTURE_URL
$oldNativePassword = $env:AINBOX_NATIVE_FIXTURE_PASSWORD
$oldTodoGraph = $env:AINBOX_TODOGRAPH_SOURCE
if ($SharedOpenCode -and -not $Native) { throw '-SharedOpenCode requires explicitly authorized -Native.' }
try {
    $env:CARGO_TARGET_DIR = Join-Path $root 'artifacts/native-permission-target'
    Push-Location $root
    try {
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo clippy --workspace --all-targets --locked -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo test --workspace --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        if ($Postgres) {
            . (Join-Path $PSScriptRoot 'ainbox-database.ps1')
            $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
            cargo test --locked --test native_permissions_postgres -- --ignored
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
        if ($Native) {
            if (-not $Postgres -or -not (Test-Path -LiteralPath (Join-Path $TodoGraphDirectory 'tests/PluginWorkshopSmoke/PluginWorkshopSmoke.csproj'))) { throw 'Native verification needs approved -Postgres and explicit -TodoGraphDirectory.' }
            if ($SharedOpenCode) {
                if ($env:XDG_STATE_HOME) { throw 'Shared verification requires normal state discovery, not a private state override.' }
                $state = (& opencode debug paths state).Trim()
                if ($LASTEXITCODE -ne 0) { throw 'Shared native service discovery failed; no fallback.' }
                $registration = Get-Content -LiteralPath (Join-Path $state 'service.json') -Raw | ConvertFrom-Json
                if (-not $registration.url -or -not ([Uri]$registration.url).IsLoopback -or -not $registration.password) { throw 'Configured authenticated loopback native service is required; no fallback.' }
                $env:AINBOX_NATIVE_FIXTURE_URL = [string]$registration.url
                $env:AINBOX_NATIVE_FIXTURE_PASSWORD = [string]$registration.password
                $env:AINBOX_TODOGRAPH_SOURCE = [IO.Path]::GetFullPath($TodoGraphDirectory)
                Write-Host 'Authorized shared OpenCode check: one owned session, configured model, owned read files only; Telegram may display its permissions.'
                cargo test --locked --test native_permissions_live -- --ignored --nocapture
            } else {
                & (Join-Path $PSScriptRoot 'invoke-private-native-permission-check.ps1') -TodoGraphDirectory $TodoGraphDirectory
            }
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    } finally { Pop-Location }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:AINBOX_TEST_DATABASE_URL = $oldDatabase
    $env:AINBOX_NATIVE_FIXTURE_URL = $oldNativeUrl
    $env:AINBOX_NATIVE_FIXTURE_PASSWORD = $oldNativePassword
    $env:AINBOX_TODOGRAPH_SOURCE = $oldTodoGraph
    Invoke-AInboxPostCheckCleanup -Name native-permission-target
}
