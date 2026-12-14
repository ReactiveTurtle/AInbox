param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^ses_[A-Za-z0-9_-]+$')]
    [string]$SessionId
)

# Read-only comparison against native API. No creation, prompts, replies or permissions.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$variables = @('AINBOX_OPENCODE_PASSWORD', 'AINBOX_TEST_OPENCODE_URL', 'AINBOX_TEST_OPENCODE_SESSION')
$previous = @{}
foreach ($name in $variables) { $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
Push-Location $root
try {
    # Build before loading credentials so dependency build scripts cannot inherit them.
    foreach ($name in $variables) { [Environment]::SetEnvironmentVariable($name, $null, 'Process') }
    $messages = & cargo test --locked --test opencode_pending_live --no-run --message-format=json
    if ($LASTEXITCODE -ne 0) { throw 'Pending reader verification build failed.' }
    $executables = @($messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'opencode_pending_live' -and
        $_.profile.test -and $_.executable
    } | ForEach-Object { $_.executable })
    if ($executables.Count -ne 1 -or -not (Test-Path -LiteralPath $executables[0])) {
        throw 'Cargo did not return one pending verification executable.'
    }

    $state = (& opencode debug paths state).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve OpenCode state directory.' }
    $registration = Get-Content -LiteralPath (Join-Path $state 'service.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $server = (& opencode service status).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $registration.url -or -not $registration.password -or
        $server -ne $registration.url -or -not ([Uri]$server).IsLoopback) {
        throw 'Running local OpenCode does not match its authenticated registration; no fallback attempted.'
    }
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', [string]$registration.password, 'Process')
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_OPENCODE_URL', $server.TrimEnd('/'), 'Process')
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_OPENCODE_SESSION', $SessionId, 'Process')
    # Run the already built test executable; never invoke Cargo with the credential loaded.
    & $executables[0] --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Read-only pending comparison failed; no session action was submitted.' }
} finally {
    foreach ($name in $variables) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
    Pop-Location
}
