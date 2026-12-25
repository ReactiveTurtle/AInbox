param(
    [Parameter(Mandatory = $true)][string]$TargetDirectory,
    [switch]$Workspace
)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through boy-scout/scripts/invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
$previousTemp = $env:TEMP
$previousTmp = $env:TMP
$names = @('AINBOX_TEST_DATABASE_URL', 'AINBOX_TEST_OPENCODE_URL', 'AINBOX_TEST_OPENCODE_SESSION',
    'AINBOX_OPENCODE_PASSWORD', 'AINBOX_BROWSER_PLAYWRIGHT', 'AINBOX_VK_BROWSER_PLAYWRIGHT')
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
    # Keep compiler scratch files on the same volume as the explicitly chosen
    # output. Do not fill the system drive or change the user's global TEMP.
    $scratch = Join-Path $target 'verification-temp'
    New-Item -ItemType Directory -Force -Path $scratch | Out-Null
    $env:TEMP = $scratch
    $env:TMP = $scratch
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --locked --test anchored_completion_http
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --locked --lib screenshots
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    # Run the specific approved runtime scenario before the slower broad suite.
    if ($Workspace) {
        cargo clippy --workspace --all-targets --locked -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo test --workspace --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    $evidence = Join-Path $target 'verification'
    New-Item -ItemType Directory -Force -Path $evidence | Out-Null
    $receipt = Join-Path $evidence ('verified-' + [Guid]::NewGuid().ToString('N') + '.json')
    [pscustomobject]@{
        sessionId = $env:BOY_SCOUT_VERIFY_SESSION
        targetDirectory = $target
        formatting = $true
        anchoredHttpTests = $true
        screenshotStorageValidation = $true
        workspaceClippyAndTests = [bool]$Workspace
        nativeOpenCode = $false
        telegram = $false
        persistence = $false
        verifiedAt = [DateTimeOffset]::UtcNow.ToString('o')
    } | ConvertTo-Json | Set-Content -LiteralPath $receipt -Encoding UTF8
    Write-Output ('PASS completion-anchor verification: ' + $receipt)
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:TEMP = $previousTemp
    $env:TMP = $previousTmp
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
}
