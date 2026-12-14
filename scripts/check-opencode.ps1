param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^ses_[A-Za-z0-9_-]+$')]
    [string]$SessionId
)

# Development-only check for an already running, registered local OpenCode service.
# No prompts, session changes, pairing, service restarts or persisted credentials.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previousPassword = [Environment]::GetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', 'Process')
$previousConsoleEncoding = [Console]::OutputEncoding
$previousOutputEncoding = $OutputEncoding
Push-Location $root
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $OutputEncoding = [Console]::OutputEncoding
    # Do not pass an OpenCode credential to dependency build scripts.
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', $null, 'Process')
    & cargo build --locked
    if ($LASTEXITCODE -ne 0) { throw 'AInbox build failed' }

    $state = (& opencode debug paths state).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve OpenCode state directory' }
    $registrationPath = Join-Path $state 'service.json'
    $registration = Get-Content -LiteralPath $registrationPath -Raw -Encoding UTF8 | ConvertFrom-Json
    $server = (& opencode service status).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'OpenCode service is not running' }
    if (-not $registration.url -or -not $registration.password) {
        throw 'Unsupported OpenCode service registration; no credential fallback was attempted'
    }
    if ($server -ne $registration.url -or -not ([Uri]$server).IsLoopback) {
        throw 'Running service and local registration do not match'
    }

    $binary = Join-Path $root 'target\debug\ainbox.exe'
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', [string]$registration.password, 'Process')
    try {
        $output = & $binary $server $SessionId
        $applicationExitCode = $LASTEXITCODE
    } finally {
        [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', $null, 'Process')
    }
    if ($applicationExitCode -ne 0) { throw "AInbox exited with code $applicationExitCode" }
    $result = ($output -join "`n") | ConvertFrom-Json
    if ($result.sessionId -ne $SessionId -or $result.messageId -notmatch '^msg_[A-Za-z0-9_-]+$') {
        throw 'AInbox returned an unexpected session or message identifier'
    }

    $raw = & opencode api get "/api/session/$SessionId/message/$($result.messageId)"
    if ($LASTEXITCODE -ne 0) { throw 'Reference message read failed' }
    $message = (($raw -join "`n") | ConvertFrom-Json).data
    if ($message.type -ne 'assistant' -or $message.finish -ne 'stop' -or
        $null -eq $message.time.completed -or $null -ne $message.error) {
        throw 'Reference message is not a completed final assistant reply'
    }
    $expectedText = ($message.content | Where-Object { $_.type -eq 'text' } | ForEach-Object { $_.text }) -join "`n"
    if (-not [string]::Equals($result.text, $expectedText, [StringComparison]::Ordinal)) {
        throw 'AInbox text differs from the reference API text'
    }

    # Report metadata only; private session text and credentials stay in memory.
    [pscustomobject]@{
        Result = 'PASS'
        SessionId = $SessionId
        MessageId = $result.messageId
        TextLength = $result.text.Length
        ExactTextMatch = $true
    } | ConvertTo-Json -Compress
} finally {
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', $previousPassword, 'Process')
    [Console]::OutputEncoding = $previousConsoleEncoding
    $OutputEncoding = $previousOutputEncoding
    Pop-Location
}
