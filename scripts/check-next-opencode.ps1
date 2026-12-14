param(
    [switch]$AllowTestPrompt,
    [ValidateRange(5, 600)]
    [int]$WaitSeconds = 120,
    [string]$ProviderId,
    [string]$ModelId,
    [string]$Variant
)

# Creates and deletes ONLY its own isolated test session. Makes one model call.
if (-not $AllowTestPrompt) {
    throw 'This check creates a test session and makes one short model call. Pass -AllowTestPrompt to authorize it.'
}
$explicitModel = $PSBoundParameters.ContainsKey('ProviderId') -or $PSBoundParameters.ContainsKey('ModelId')
if ($explicitModel -and ([string]::IsNullOrWhiteSpace($ProviderId) -or [string]::IsNullOrWhiteSpace($ModelId))) {
    throw 'ProviderId and ModelId must both be nonempty when selecting a test model'
}
if ($PSBoundParameters.ContainsKey('Variant') -and (-not $explicitModel -or [string]::IsNullOrWhiteSpace($Variant))) {
    throw 'A nonempty Variant requires an explicit ProviderId and ModelId'
}

function Get-TestDiagnostic {
    param([string]$Server, [hashtable]$Headers, [string]$SessionId, [object]$Admission, [long]$DeadlineAt)
    $issues = [Collections.Generic.List[string]]::new()
    function Read-Snapshot {
        param([string]$Path, [string]$Label)
        try { Invoke-RestMethod -Method Get -Uri "$Server$Path" -Headers $Headers -TimeoutSec 10 }
        catch { $issues.Add($Label); $null }
    }
    $state = (Read-Snapshot "/api/session/$SessionId" 'session').data
    $messages = (Read-Snapshot "/api/session/$SessionId/message?limit=10&order=desc" 'messages').data
    $inbox = (Read-Snapshot "/api/session/$SessionId/inbox" 'inbox').data
    $forms = (Read-Snapshot "/api/session/$SessionId/form" 'forms').data
    $permissions = (Read-Snapshot "/api/session/$SessionId/permission" 'permissions').data
    [pscustomobject]@{
        Diagnostic = 'SourceStateBeforeCleanup'
        SessionId = $SessionId
        DeadlineAt = $DeadlineAt
        SnapshotAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        Agent = $state.agent
        ProviderId = $state.model.providerID
        ModelId = $state.model.id
        Outcome = $state.outcome
        BusyAt = $state.time.busy
        IdleAt = $state.time.idle
        AdmissionType = $Admission.data.type
        AdmissionDelivery = $Admission.data.delivery
        InboxCount = @($inbox | Where-Object { $null -ne $_ }).Count
        FormCount = @($forms | Where-Object { $null -ne $_ }).Count
        PermissionCount = @($permissions | Where-Object { $null -ne $_ }).Count
        Messages = @($messages | Where-Object { $null -ne $_ } | ForEach-Object {
            [pscustomobject]@{
                Type = $_.type; Finish = $_.finish; Outcome = $_.outcome
                Completed = ($null -ne $_.time.completed); HasError = ($null -ne $_.error)
                ErrorType = $_.error.type; ErrorStatus = $_.error.status
                ProviderId = $_.model.providerID; ModelId = $_.model.id
                TextParts = @($_.content | Where-Object { $_.type -eq 'text' }).Count
                ToolParts = @($_.content | Where-Object { $_.type -eq 'tool' }).Count
            }
        })
        ReadFailures = @($issues)
    }
}

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previousPassword = [Environment]::GetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', 'Process')
$previousConsoleEncoding = [Console]::OutputEncoding
$previousOutputEncoding = $OutputEncoding
$child = $null
$childStarted = $false
$testSession = $null
$headers = $null
$promptSent = $false
$completed = $false
$cleanupOk = $true
$stderr = $null
$admission = $null
$deadlineAt = 0L
Push-Location $root
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $OutputEncoding = [Console]::OutputEncoding
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', $null, 'Process')
    & cargo build --locked
    if ($LASTEXITCODE -ne 0) { throw 'AInbox build failed' }

    $state = (& opencode debug paths state).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve OpenCode state directory' }
    $registration = Get-Content -LiteralPath (Join-Path $state 'service.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $server = (& opencode service status).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'OpenCode service is not running' }
    $uri = [Uri]$server
    if (-not $registration.password -or $server -ne $registration.url -or -not $uri.IsLoopback -or
        $uri.Scheme -notin @('http', 'https') -or $uri.UserInfo -or $uri.Query -or $uri.Fragment -or $uri.AbsolutePath -ne '/') {
        throw 'Unsupported or mismatched local service registration; no fallback was attempted'
    }
    # Use the same existing local authentication context; never print the header.
    $credentials = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('opencode:' + $registration.password))
    $headers = @{ Authorization = 'Basic ' + $credentials }
    $create = @{
        title = 'AInbox ITR-003 isolated completion check'
        location = @{ directory = $root }
        permissions = @(@{ action = '*'; resource = '*'; effect = 'deny' })
    }
    if ($explicitModel) {
        $create.model = @{ providerID = $ProviderId; id = $ModelId }
        if ($Variant) { $create.model.variant = $Variant }
    }
    $body = $create | ConvertTo-Json -Depth 5 -Compress
    $created = Invoke-RestMethod -Method Post -Uri "$server/api/session" -Headers $headers -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body)) -TimeoutSec 30
    if ($created.data.id -notmatch '^ses_[A-Za-z0-9_-]+$') { throw 'Test session creation did not return a valid ID' }
    $testSession = [string]$created.data.id
    if ($explicitModel -and ($created.data.model.providerID -ne $ProviderId -or
        $created.data.model.id -ne $ModelId -or ($Variant -and $created.data.model.variant -ne $Variant))) {
        throw 'OpenCode did not select the requested model for the test session; no prompt was sent'
    }

    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $root 'target\debug\ainbox.exe'
    $start.Arguments = 'next --diagnostics "{0}" "{1}"' -f $server, $testSession
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
    $start.EnvironmentVariables['AINBOX_OPENCODE_PASSWORD'] = [string]$registration.password
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $start
    if (-not $child.Start()) { throw 'Could not start AInbox next' }
    $childStarted = $true
    $stdout = $child.StandardOutput.ReadToEndAsync()
    $ready = $child.StandardError.ReadLineAsync()
    if (-not $ready.Wait(30000) -or $ready.GetAwaiter().GetResult() -notlike 'AInbox: subscribed to session *') {
        throw 'AInbox did not acknowledge a live subscription; the test prompt was not sent'
    }
    $stderr = $child.StandardError.ReadToEndAsync()

    $marker = 'AINBOX_COMPLETION_' + [Guid]::NewGuid().ToString('N')
    $prompt = @{ text = "Return exactly this single line: $marker . Do not call any tools, change files, or add explanations." } | ConvertTo-Json -Compress
    $promptSent = $true
    $admission = Invoke-RestMethod -Method Post -Uri "$server/api/session/$testSession/prompt" -Headers $headers -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($prompt)) -TimeoutSec 30
    if (-not $child.WaitForExit($WaitSeconds * 1000)) {
        $deadlineAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        throw 'AInbox did not receive a completion before the check deadline'
    }
    if ($child.ExitCode -ne 0) { throw "AInbox next exited with code $($child.ExitCode); no fallback was attempted" }
    $result = $stdout.GetAwaiter().GetResult() | ConvertFrom-Json
    $eventTrace = @($stderr.GetAwaiter().GetResult() -split '\r?\n' | Where-Object { $_ -match '^AInbox event: type=session\.(execution|step)\.[a-z]+ seq=(\d+|missing)$' })
    if ($result.sessionId -ne $testSession -or $result.eventId -notmatch '^evt_[A-Za-z0-9_-]+$' -or
        $result.messageId -notmatch '^msg_[A-Za-z0-9_-]+$' -or -not $result.text.Contains($marker)) {
        throw 'Completion did not match the isolated test session/prompt'
    }
    $reference = Invoke-RestMethod -Method Get -Uri "$server/api/session/$testSession/message/$($result.messageId)" -Headers $headers -TimeoutSec 30
    $message = $reference.data
    if ($explicitModel -and ($message.model.providerID -ne $ProviderId -or
        $message.model.id -ne $ModelId -or ($Variant -and $message.model.variant -ne $Variant))) {
        throw 'The source reply model differs from the explicitly selected test model'
    }
    $text = ($message.content | Where-Object { $_.type -eq 'text' } | ForEach-Object { $_.text }) -join "`n"
    if ($message.type -ne 'assistant' -or $message.finish -ne 'stop' -or $null -eq $message.time.completed -or
        $null -ne $message.error -or -not [string]::Equals($text, $result.text, [StringComparison]::Ordinal)) {
        throw 'Completion text differs from the final source message'
    }
    $completed = $true
    $report = [pscustomobject]@{ Result = 'PASS'; SessionId = $testSession; EventId = $result.eventId;
        MessageId = $result.messageId; TextLength = $result.text.Length; ExactTextMatch = $true; TestSessionRemoved = $false; EventTrace = $eventTrace;
        ProviderId = $message.model.providerID; ModelId = $message.model.id; Variant = $message.model.variant }
} catch {
    # Capture evidence before interrupt/delete. Never output raw stderr or message text.
    if ($childStarted -and -not $child.HasExited) { $child.Kill(); $null = $child.WaitForExit(5000) }
    if ($testSession -and $headers) {
        $diagnostic = Get-TestDiagnostic -Server $server -Headers $headers -SessionId $testSession -Admission $admission -DeadlineAt $deadlineAt
        $trace = @()
        if ($null -ne $stderr -and $stderr.Wait(5000)) {
            $trace = @($stderr.GetAwaiter().GetResult() -split '\r?\n' | Where-Object { $_ -match '^AInbox event: type=session\.(execution|step)\.[a-z]+ seq=(\d+|missing)$' })
        }
        $diagnostic | Add-Member -NotePropertyName EventTrace -NotePropertyValue $trace
        $diagnostic | ConvertTo-Json -Depth 6 -Compress
    }
    throw
} finally {
    if ($null -ne $child) {
        if ($childStarted -and -not $child.HasExited) { $child.Kill(); $null = $child.WaitForExit(5000) }
        $child.Dispose()
    }
    if ($testSession -and $headers) {
        if ($promptSent -and -not $completed) {
            try { $null = Invoke-RestMethod -Method Post -Uri "$server/api/session/$testSession/interrupt" -Headers $headers -ContentType 'application/json' -Body '{}' -TimeoutSec 15 }
            catch { Write-Warning "Could not interrupt the owned test session $testSession" }
        }
        try { $null = Invoke-RestMethod -Method Delete -Uri "$server/api/session/$testSession" -Headers $headers -TimeoutSec 15 }
        catch { $cleanupOk = $false; Write-Warning "Could not remove the owned test session $testSession" }
    }
    [Environment]::SetEnvironmentVariable('AINBOX_OPENCODE_PASSWORD', $previousPassword, 'Process')
    [Console]::OutputEncoding = $previousConsoleEncoding
    $OutputEncoding = $previousOutputEncoding
    Pop-Location
}
if (-not $cleanupOk) { throw 'Test session cleanup failed' }
$report.TestSessionRemoved = $true
$report | ConvertTo-Json -Compress
