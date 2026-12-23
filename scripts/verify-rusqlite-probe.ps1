param([switch]$ResolveOnly, [switch]$FormatOwned)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$root = Split-Path -Parent $PSScriptRoot
$probe = Join-Path $root '.agent-work/tasks/integration-model/rusqlite-probe'
$manifest = Join-Path $probe 'Cargo.toml'
$target = Join-Path $root 'artifacts/choices-target'
$output = Join-Path $root ('artifacts/rusqlite-probe/' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$oldTarget = $env:CARGO_TARGET_DIR
$oldBuild = $env:CARGO_BUILD_BUILD_DIR
$oldOutput = $env:AINBOX_RUSQLITE_PROBE_ARTIFACTS
$status = 'failed'
try {
    $env:CARGO_TARGET_DIR = $target
    $env:CARGO_BUILD_BUILD_DIR = $target
    $env:AINBOX_RUSQLITE_PROBE_ARTIFACTS = $output
    $files = @((Join-Path $probe 'src/lib.rs'), (Join-Path $root 'src/sqlite/migrations.rs'))
    if ($FormatOwned) { & rustfmt --edition 2024 --config skip_children=true @files; if ($LASTEXITCODE -ne 0) { throw 'Probe formatting failed.' } }
    & rustfmt --edition 2024 --check --config skip_children=true @files
    if ($LASTEXITCODE -ne 0) { throw 'Probe formatting check failed.' }
    if ($ResolveOnly) {
        & cargo generate-lockfile --manifest-path $manifest
        if ($LASTEXITCODE -ne 0) { throw 'Probe dependency resolution failed.' }
    }
    $metadataText = & cargo metadata --format-version 1 --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw 'Probe metadata failed; no build was started.' }
    $metadata = $metadataText | ConvertFrom-Json
    $names = @($metadata.packages | ForEach-Object { $_.name })
    $forbidden = @($names | Where-Object { $_ -in @('parking_lot','parking_lot_core','futures-intrusive') -or $_ -eq 'sqlx' -or $_.StartsWith('sqlx-') })
    if ($forbidden.Count -gt 0) { throw ('Probe dependency guard failed: ' + ($forbidden -join ', ')) }
    $packages = @($metadata.packages | ForEach-Object { [pscustomobject]@{ name=$_.name; version=$_.version; source=$_.source } })
    [IO.File]::WriteAllText((Join-Path $output 'packages.json'), ($packages | ConvertTo-Json -Depth 4))
    if (-not $ResolveOnly) {
        & cargo clippy --locked --manifest-path $manifest --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw 'Probe Clippy failed; no automatic retry or alternative flags.' }
        & cargo test --locked --manifest-path $manifest --lib
        if ($LASTEXITCODE -ne 0) { throw 'Probe runtime tests failed; no automatic retry.' }
    }
    $status = 'passed'
} finally {
    [IO.File]::WriteAllText((Join-Path $output 'receipt.json'), (@{ status=$status; resolveOnly=[bool]$ResolveOnly; session=$env:BOY_SCOUT_VERIFY_SESSION;
        checkedAt=[DateTimeOffset]::UtcNow.ToString('o'); scope='isolated rusqlite probe, not root AInbox/HTTP/legacy/production'; packages='packages.json' } | ConvertTo-Json))
    $env:CARGO_TARGET_DIR = $oldTarget
    $env:CARGO_BUILD_BUILD_DIR = $oldBuild
    $env:AINBOX_RUSQLITE_PROBE_ARTIFACTS = $oldOutput
    Invoke-AInboxPostCheckCleanup -Name choices-target
    Write-Host ('Probe receipt: ' + (Join-Path $output 'receipt.json'))
}
