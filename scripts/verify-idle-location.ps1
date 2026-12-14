param(
    [switch]$Native,
    [Parameter(Mandatory = $true)][string]$TargetDirectory
)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through boy-scout/scripts/invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
$names = @('AINBOX_TEST_OPENCODE_URL', 'AINBOX_TEST_OPENCODE_SESSION', 'AINBOX_TEST_PASSIVE_DIRECTORY', 'AINBOX_OPENCODE_PASSWORD')
$previous = @{}
foreach ($name in $names) {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
    [Environment]::SetEnvironmentVariable($name, $null, 'Process')
}
Push-Location $root
try {
    $target = [IO.Path]::GetFullPath($TargetDirectory)
    $installedTarget = [IO.Path]::GetFullPath((Join-Path $root 'target')).TrimEnd('\')
    if ($target -ieq $installedTarget -or $target.StartsWith($installedTarget + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Verification must not write into the installed Cargo target.'
    }
    $env:CARGO_TARGET_DIR = $target
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Native) {
        $messages = @(cargo test --locked --test passive_pending_live --no-run --message-format=json)
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $executables = @($messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
            $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'passive_pending_live' -and $_.profile.test -and $_.executable
        } | ForEach-Object { $_.executable })
        if ($executables.Count -ne 1) { throw 'Expected one prepared passive native regression executable.' }
        & (Join-Path $PSScriptRoot 'diagnose-passive-location-read.ps1') -PassiveProbeExecutable $executables[0]
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    $prepared = Join-Path $target 'debug/ainbox.exe'
    if (-not (Test-Path -LiteralPath $prepared -PathType Leaf)) { throw 'Tested executable is missing.' }
    $receipt = Join-Path $root ('artifacts/idle-location-reload/verified-' + [Guid]::NewGuid().ToString('N') + '.json')
    [pscustomobject]@{
        preparedExecutable = $prepared
        preparedSha256 = (Get-FileHash -LiteralPath $prepared -Algorithm SHA256).Hash
        formatting = $true
        clippy = $true
        workspaceTests = $true
        nativeVerified = [bool]$Native
        verifiedAt = [DateTimeOffset]::UtcNow.ToString('o')
    } | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding UTF8
    Write-Output ('PASS verification receipt: ' + $receipt)
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
}
