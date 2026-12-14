param([string]$PassiveProbeExecutable)
$ErrorActionPreference = 'Stop'
if (-not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Run through boy-scout/scripts/invoke-verify.ps1.' }
$root = Split-Path -Parent $PSScriptRoot
$nonce = [Guid]::NewGuid().ToString('N')
$directory = Join-Path $env:LOCALAPPDATA ('Temp/opencode/ainbox-passive-location-' + $nonce)
$output = Join-Path $root ('artifacts/idle-location-reload/' + $nonce)
[IO.Directory]::CreateDirectory($directory) | Out-Null
[IO.Directory]::CreateDirectory($output) | Out-Null
$session = $null
$headers = $null
$server = $null
$rows = [Collections.Generic.List[object]]::new()
function Request([string]$Method, [string]$Path, $Body = $null) {
    $args = @{ Method = $Method; Uri = ($server.TrimEnd('/') + $Path); Headers = $headers; TimeoutSec = 30 }
    if ($null -ne $Body) {
        $args.ContentType = 'application/json'
        $args.Body = [Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Compress -Depth 8))
    }
    Invoke-RestMethod @args
}
function Loaded {
    $locations = @(Request 'Get' '/api/debug/location')
    return @($locations | Where-Object { $_.directory -eq $directory }).Count -ne 0
}
function Evict {
    Request 'Delete' ('/api/debug/location?location[directory]=' + [Uri]::EscapeDataString($directory)) | Out-Null
    if (Loaded) { throw 'Owned location did not unload.' }
}
try {
    # Same canonical discovery/authentication as check-opencode-pending.ps1.
    $state = (& opencode debug paths state).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot discover OpenCode state.' }
    $registration = Get-Content -LiteralPath (Join-Path $state 'service.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $server = (& opencode service status).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $registration.password -or $server -ne $registration.url -or -not ([Uri]$server).IsLoopback) {
        throw 'No matching authenticated local service; no fallback.'
    }
    $headers = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('opencode:' + $registration.password)) }
    $schema = Request 'Get' '/openapi.json'
    $patch = $schema.paths.PSObject.Properties['/api/session/{sessionID}'].Value.patch.requestBody.content.'application/json'.schema
    if (-not $patch.properties.archived) { throw 'Installed archive payload needs inspection before creating a test session.' }
    $before = Request 'Get' '/api/info'
    $created = Request 'Post' '/api/session' @{ title = ('AInbox passive-read diagnostic ' + $nonce); location = @{ directory = $directory }; permissions = @(@{ action = '*'; resource = '*'; effect = 'deny' }) }
    $session = [string]$created.data.id
    if ($session -notmatch '^ses_[A-Za-z0-9_-]+$' -or $created.data.location.directory -ne $directory) { throw 'Unexpected test session identity.' }
    Request 'Patch' ('/api/session/' + $session) @{ archived = $true } | Out-Null
    foreach ($suffix in @('', '/form', '/permission')) {
        Evict
        $started = [DateTimeOffset]::UtcNow.ToString('o')
        $result = Request 'Get' ('/api/session/' + $session + $suffix)
        $rows.Add([pscustomobject]@{ endpoint = ('/api/session/{owned-id}' + $suffix); startedAt = $started; locationLoadedAfterRead = (Loaded); itemCount = @($result.data).Count })
    }
    if ($PassiveProbeExecutable) {
        if (-not (Test-Path -LiteralPath $PassiveProbeExecutable -PathType Leaf)) { throw 'Prepared passive verification executable is missing.' }
        Evict
        $names = @('AINBOX_TEST_OPENCODE_URL', 'AINBOX_TEST_OPENCODE_SESSION', 'AINBOX_TEST_PASSIVE_DIRECTORY', 'AINBOX_OPENCODE_PASSWORD')
        $previous = @{}
        foreach ($name in $names) { $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
        try {
            $env:AINBOX_TEST_OPENCODE_URL = $server.TrimEnd('/')
            $env:AINBOX_TEST_OPENCODE_SESSION = $session
            $env:AINBOX_TEST_PASSIVE_DIRECTORY = $directory
            $env:AINBOX_OPENCODE_PASSWORD = [string]$registration.password
            & $PassiveProbeExecutable --ignored --nocapture
            if ($LASTEXITCODE -ne 0) { throw 'Passive native regression failed.' }
            if (Loaded) { throw 'Passive native verification left the owned location loaded.' }
            $rows.Add([pscustomobject]@{ endpoint = 'AInbox interactions x3'; locationLoadedAfterRead = $false; passed = $true })
        } finally {
            foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
        }
    }
    $after = Request 'Get' '/api/info'
    if ($before.pid -ne $after.pid) { throw 'Shared server changed during diagnostic.' }
    $rows | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $output 'result.json') -Encoding UTF8
    $rows | ConvertTo-Json -Depth 5
    Write-Output ('Evidence: ' + (Join-Path $output 'result.json'))
} finally {
    if ($session -and $headers) { Request 'Delete' ('/api/session/' + $session) | Out-Null }
    if ($headers) { Evict }
    if (Test-Path -LiteralPath $directory) { [IO.Directory]::Delete($directory, $false) }
    $headers = $null
    $registration = $null
}
