[CmdletBinding(DefaultParameterSetName = 'Source')]
param(
    [Parameter(ParameterSetName = 'Source')][switch]$Keyring,
    [Parameter(ParameterSetName = 'Source')][switch]$Loader,
    [Parameter(Mandatory = $true, ParameterSetName = 'Staged')]
    [ValidatePattern('\A[A-Za-z0-9][A-Za-z0-9_-]{0,63}\z')]
    [string]$StagedName
)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through invoke-verify.ps1.' }
$package = Join-Path (Split-Path -Parent $PSScriptRoot) 'integrations/opencode'
if ($PSCmdlet.ParameterSetName -eq 'Staged') {
    if ($StagedName -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') { throw 'Reserved Windows output name.' }
    $binary = (Get-Command opencode -CommandType Application | Select-Object -First 1).Source
    & node (Join-Path $package 'scripts/verify-loader.mjs') $binary $StagedName
    if ($LASTEXITCODE -ne 0) { throw 'Private staged OpenCode loader verification failed; no shared-service fallback.' }
    return
}
& node --check (Join-Path $package 'src/index.mjs')
if ($LASTEXITCODE -ne 0) { throw 'OpenCode plugin entrypoint syntax check failed.' }
& npm.cmd --prefix $package test
if ($LASTEXITCODE -ne 0) { throw 'Isolated OpenCode integration tests failed.' }
if ($Keyring) {
    & npm.cmd --prefix $package run verify:keyring
    if ($LASTEXITCODE -ne 0) { throw 'OS credential store verification failed.' }
}
if ($Loader) {
    $binary = (Get-Command opencode -CommandType Application | Select-Object -First 1).Source
    & node (Join-Path $package 'scripts/verify-loader.mjs') $binary
    if ($LASTEXITCODE -ne 0) { throw 'Private OpenCode loader verification failed; no shared-service fallback.' }
}
