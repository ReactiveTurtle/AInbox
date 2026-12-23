param([switch]$FormatOwned, [switch]$ResolveNative, [switch]$GraphOnly, [switch]$PolicyOnly)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through the shared invoke-verify.ps1 lock.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$oldTarget = $env:CARGO_TARGET_DIR
$oldBuild = $env:CARGO_BUILD_BUILD_DIR
$output = Join-Path (Split-Path -Parent $PSScriptRoot) ('artifacts/sqlite-foundation/' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$status = 'failed'
$formatExit = $null
$ownedFormatExit = $null
$clippyExit = $null
$testsExit = $null
$buildExit = $null
$ownedFiles = @(
    'src/sqlite.rs', 'src/sqlite/inbox.rs', 'src/sqlite/choices.rs', 'src/sqlite/text_requests.rs',
    'src/sqlite/consumers.rs', 'src/sqlite/events.rs', 'src/sqlite/integrations.rs', 'src/sqlite/tests.rs',
    'src/screenshots.rs', 'src/lib.rs', 'src/main.rs', 'src/service.rs', 'src/service/cli.rs', 'src/service/http/openapi.rs',
    'tests/inbox_sqlite.rs', 'tests/integrations_sqlite.rs', 'tests/integration_events_sqlite.rs',
    'tests/consumer_inbox_sqlite.rs', 'tests/consumer_admin_sqlite.rs', 'tests/support/sqlite_fixture.rs', 'tests/core_runtime.rs', 'tests/inbox_http.rs', 'tests/service_logging_cli.rs',
    'tests/choices_postgres.rs', 'tests/completion_attachments_postgres.rs', 'tests/completion_live.rs',
    'tests/completion_postgres.rs', 'tests/delivery.rs', 'tests/inbox_postgres.rs', 'tests/inbox_terminal_postgres.rs',
    'tests/native_permissions_live.rs', 'tests/native_permissions_postgres.rs', 'tests/telegram_cleanup.rs',
    'tests/telegram_connection_live.rs', 'tests/telegram_postgres.rs', 'tests/text_workflow.rs'
)
$policyFiles = @('src/integrations.rs', 'src/service/integration_admin.rs', 'src/service/core.rs', 'src/sqlite/migrations.rs', 'tests/integration_policy_sqlite.rs')
$ownedFiles += $policyFiles
if ($PolicyOnly) { $ownedFiles = $policyFiles + @('src/service.rs', 'src/sqlite/integrations.rs', 'src/sqlite/tests.rs') }
try {
    $env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts/choices-target'
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
    Push-Location (Split-Path -Parent $PSScriptRoot)
    try {
        $compiler = & rustc -vV
        if ($LASTEXITCODE -ne 0) { throw 'Cannot identify the installed Rust host.' }
        [IO.File]::WriteAllText((Join-Path $output 'rustc.txt'), ($compiler -join "`n"))
        $hostTarget = ($compiler | Where-Object { $_ -match '^host: ' }) -replace '^host: ', ''
        if (-not $hostTarget -or $hostTarget -notmatch '-pc-windows-msvc$') { throw 'Expected the approved native Windows MSVC host.' }
        if ($env:CARGO_BUILD_TARGET -and $env:CARGO_BUILD_TARGET -ne $hostTarget) { throw 'Configured Cargo target differs from the graph preflight host.' }
        if ($ResolveNative) {
            & cargo metadata --offline --no-default-features --filter-platform $hostTarget --format-version 1 | Out-Null
            if ($LASTEXITCODE -ne 0) { throw 'Minimal offline native dependency resolution failed; no build was started.' }
        }
        $metadataText = & cargo metadata --offline --locked --no-default-features --filter-platform $hostTarget --format-version 1
        if ($LASTEXITCODE -ne 0) { throw 'Offline default graph unavailable; no build was started.' }
        $metadata = $metadataText | ConvertFrom-Json
        $ids = @($metadata.resolve.nodes | ForEach-Object { $_.id })
        $packages = @($metadata.packages | Where-Object { $_.id -in $ids })
        $forbidden = @($packages | Where-Object { $_.name -in @('parking_lot', 'parking_lot_core', 'futures-intrusive', 'sqlx') -or $_.name.StartsWith('sqlx-') })
        [IO.File]::WriteAllText((Join-Path $output 'packages.json'), ($packages | Select-Object name,version,id | ConvertTo-Json -Depth 4))
        if ($forbidden.Count -gt 0) { throw ('Unsafe default graph; no build was started: ' + (($forbidden | ForEach-Object { $_.name }) -join ', ')) }
        & cargo tree --offline --locked --no-default-features --target $hostTarget --edges normal,build,dev --prefix none | Out-File (Join-Path $output 'tree.txt') -Encoding utf8
        if ($LASTEXITCODE -ne 0) { throw 'Offline default dependency tree failed; no build was started.' }
        if ($GraphOnly) { $status = 'graph-only'; return }
        if ($FormatOwned) {
            & rustfmt --edition 2024 --config skip_children=true @ownedFiles
            if ($LASTEXITCODE -ne 0) { throw 'SQLite adapter formatting failed.' }
        }
        & rustfmt --edition 2024 --check --config skip_children=true @ownedFiles
        $ownedFormatExit = $LASTEXITCODE
        if ($ownedFormatExit -ne 0) { throw 'Owned Rust formatting check failed.' }
        cargo fmt --all -- --check
        $formatExit = $LASTEXITCODE
        if ($formatExit -ne 0) { Write-Warning 'Whole-workspace formatting failed. Continuing independent default checks; the overall result will still fail. No unrelated source is reformatted.' }
        cargo clippy --offline --workspace --all-targets --locked --no-default-features -- -D warnings
        $clippyExit = $LASTEXITCODE
        if ($clippyExit -ne 0) { throw 'Rust static analysis failed.' }
        cargo test --offline --locked --no-default-features --test integration_policy_sqlite
        if ($LASTEXITCODE -ne 0) { throw 'Integration policy HTTP/SQLite tests failed.' }
        cargo test --offline --workspace --locked --no-default-features
        $testsExit = $LASTEXITCODE
        if ($testsExit -ne 0) { throw 'Rust tests failed.' }
        cargo build --offline --locked --no-default-features
        $buildExit = $LASTEXITCODE
        if ($buildExit -ne 0) { throw 'Default core build failed.' }
        if ($formatExit -ne 0) { throw 'Independent default checks completed, but whole-workspace formatting failed.' }
        $status = 'passed'
    } finally { Pop-Location }
} finally {
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_BUILD_BUILD_DIR = $oldBuild
    [IO.File]::WriteAllText((Join-Path $output 'receipt.json'), (@{status=$status;formatExit=$formatExit;ownedFormatExit=$ownedFormatExit;clippyExit=$clippyExit;testsExit=$testsExit;buildExit=$buildExit;session=$env:BOY_SCOUT_VERIFY_SESSION;checkedAt=[DateTimeOffset]::UtcNow.ToString('o');target='artifacts/choices-target';scope='default/core only, not legacy or production'} | ConvertTo-Json))
    Invoke-AInboxPostCheckCleanup -Name choices-target
    Write-Host ('SQLite foundation receipt: ' + (Join-Path $output 'receipt.json'))
}
