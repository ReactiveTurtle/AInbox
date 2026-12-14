param([string]$TodoGraphUrl = 'http://127.0.0.1:5207')

# One owned empty chat through the installed TodoGraph. No model calls/tasks/replies.
# The chat registry retains its own audit record; only the native test session is deleted.
$ErrorActionPreference = 'Stop'
$uri = [Uri]$TodoGraphUrl
if (-not $uri.IsLoopback -or $uri.UserInfo -or $uri.Query -or $uri.Fragment -or $uri.AbsolutePath -ne '/') { throw 'Select a loopback TodoGraph origin.' }
$root = Split-Path -Parent $PSScriptRoot
$title = 'AInbox provenance check ' + [Guid]::NewGuid().ToString('N')
$sessionId = $null
$started = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
try {
    $body = @{ title = $title; directory = $root; parentChatId = $null } | ConvertTo-Json -Compress
    $chat = Invoke-RestMethod -Method Post -Uri ($TodoGraphUrl.TrimEnd('/') + '/api/chats') -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) -TimeoutSec 20
    if (-not $chat.chatId) { throw 'TodoGraph did not return an owned ChatId.' }
    $path = '/api/session?limit=100&order=desc&search=' + [Uri]::EscapeDataString($title)
    $raw = & opencode api get $path
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the owned native chat; inspect its unique test title, not arbitrary sessions.' }
    $foundSessions = @(($raw -join "`n" | ConvertFrom-Json).data | Where-Object {
        $_.title -eq $title -and $_.location.directory -eq $root -and $_.time.created -ge $started
    })
    if ($foundSessions.Count -ne 1 -or $foundSessions[0].id -notmatch '^ses_[A-Za-z0-9_-]+$') {
        throw 'Owned test chat could not be identified unambiguously; no session was deleted.'
    }
    $sessionId = [string]$foundSessions[0].id
    $raw = & opencode api get ('/api/session/' + $sessionId)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot verify owned native metadata.' }
    $native = ($raw -join "`n" | ConvertFrom-Json).data
    if ($native.id -ne $sessionId -or $native.title -ne $title -or $native.metadata.ainbox.createdBy -ne 'todograph') { throw 'Installed TodoGraph did not return the exact marked native session.' }
    $result = [ordered]@{ result = 'PASS'; installedTodoGraph = $TodoGraphUrl; createdBy = 'todograph'; modelCalls = 0; chatId = $chat.chatId; sessionId = $sessionId; testTitle = $title; registryAuditRecordRetained = $true; checkedAt = [DateTimeOffset]::UtcNow.ToString('o') }
} finally {
    if ($sessionId) {
        $null = & opencode api delete ('/api/session/' + $sessionId)
        if ($LASTEXITCODE -ne 0) { throw 'Owned native test cleanup failed.' }
    }
}
$directory = Join-Path $root 'artifacts/completion-live'
[IO.Directory]::CreateDirectory($directory) | Out-Null
$result | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $directory 'installed-todograph-provenance.json') -Encoding UTF8
$result | ConvertTo-Json
