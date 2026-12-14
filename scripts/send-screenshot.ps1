<#
.SYNOPSIS
Stage one PNG with an exact native message binding, without a final-answer link.
.DESCRIPTION
Uses an existing one-time local OS grant; never reads the bot token or database.
Reuse RequestId with the SAME file after an uncertain HTTP admission. pending/sending
are not Telegram acceptance. unknown must be checked manually, not sent under a new ID.
By default requires SessionId and identifies the current literal helper tool call,
or accepts an explicit AnchorMessageId. It does not send before the exact final.
Only explicit -Standalone uses the legacy independent delivery.
Only PNG, at most 8 MiB. No arbitrary destination or URL. Read-only -StatusOnly checks
an existing request and does not upload a file. Requires the owned target/debug service.
#>
[CmdletBinding()]
param(
    [string]$File,
    [Parameter(Mandatory=$true)][ValidatePattern('^[A-Za-z0-9_-]{1,120}$')][string]$RequestId,
    [string]$Origin = 'http://127.0.0.1:5218',
    [ValidatePattern('^ses_[A-Za-z0-9_-]+$')][string]$SessionId,
    [ValidatePattern('^msg_[A-Za-z0-9_-]+$')][string]$AnchorMessageId,
    [switch]$Standalone,
    [switch]$StatusOnly,
    [string]$ReportPath
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'screenshot-json.ps1')
. (Join-Path $PSScriptRoot 'screenshot-anchor.ps1')
$uri = [Uri]$Origin
if ($uri.Scheme -ne 'http' -or $uri.Host -ne '127.0.0.1' -or $uri.IsDefaultPort -or $uri.UserInfo -or $uri.Query -or $uri.Fragment -or $Origin.EndsWith('/') -or $uri.AbsolutePath -ne '/') { throw 'Select http://127.0.0.1:port without trailing slash.' }
if (-not $StatusOnly) {
    if ($Standalone -and ($SessionId -or $AnchorMessageId)) { throw 'Choose bound staging or explicit standalone delivery, not both.' }
    if (-not $Standalone -and -not $SessionId) { throw 'Provide the exact current OpenCode SessionId; no implicit latest session is allowed.' }
    $path = (Resolve-Path -LiteralPath $File).Path
    $info = Get-Item -LiteralPath $path
    if ($info.PSIsContainer -or $info.Length -lt 45 -or $info.Length -gt 8388608) { throw 'Provide a PNG file of at most 8 MiB.' }
}
$executable = [IO.Path]::GetFullPath((Join-Path $root 'target\debug\ainbox.exe'))
$listeners = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $uri.Port -State Listen)
if ($listeners.Count -ne 1) { throw 'A single owned AInbox listener is required.' }
$server = Get-CimInstance Win32_Process -Filter ('ProcessId = ' + $listeners[0].OwningProcess)
if (-not $server -or $server.ExecutablePath -ne $executable) { throw 'The port is not served by this AInbox executable.' }
$owner = Invoke-CimMethod -InputObject $server -MethodName GetOwnerSid
if ($owner.ReturnValue -ne 0 -or $owner.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) { throw 'The AInbox service is not owned by this Windows user.' }
$directory = Join-Path $env:LOCALAPPDATA ('AInbox/grants/' + [Guid]::NewGuid().ToString('N'))
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.SetOwner($sid)
$acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
[IO.Directory]::CreateDirectory($directory) | Out-Null
$session = New-Object Microsoft.PowerShell.Commands.WebRequestSession
$headers = @{ Origin = $Origin; 'X-AInbox-Admin' = '1' }
try {
    Set-Acl -LiteralPath $directory -AclObject $acl
    $grantFile = Join-Path $directory 'open.html'
    Write-Verbose 'AInbox: preparing the one-time local grant.'
    & $executable admin prepare $Origin $grantFile
    if ($LASTEXITCODE -ne 0) { throw 'Could not prepare the existing local grant.' }
    $html = [IO.File]::ReadAllText($grantFile)
    $match = [regex]::Match($html, 'name=grant value="([^"]+)"')
    if (-not $match.Success) { throw 'Unexpected local grant format.' }
    # The grant and the resulting cookie stay in memory, never stdout or a report.
    Write-Verbose 'AInbox: consuming the local grant through HTTP.'
    Invoke-WebRequest -UseBasicParsing -Uri ($Origin + '/admin/unlock') -Method Post -Headers @{ Origin = 'null' } -Body @{ grant = $match.Groups[1].Value } -WebSession $session -TimeoutSec 20 | Out-Null
    $html = $null; $match = $null
    $statusUri = $Origin + '/admin/telegram/screenshots/' + $RequestId
    if ($StatusOnly) {
        Write-Verbose 'AInbox: reading the saved screenshot status without uploading.'
        $result = Invoke-ScreenshotJson @{ Uri = $statusUri; Headers = $headers; WebSession = $session; TimeoutSec = 20 }
    } else {
        Write-Verbose 'AInbox: checking the confirmed recipient and delivery configuration.'
        $settings = Invoke-ScreenshotJson @{ Uri = ($Origin + '/admin/telegram'); Headers = $headers; WebSession = $session; TimeoutSec = 20 }
        if (-not $settings.recipient -or -not $settings.deliveryEnabled) { throw 'AInbox needs an already-confirmed recipient and enabled delivery.' }
        if (-not $Standalone) {
            $protocol = Invoke-ScreenshotJson @{ Uri = ($Origin + '/admin/telegram/screenshots-protocol'); Headers = $headers; WebSession = $session; TimeoutSec = 20 }
            if ($protocol.mode -ne 'anchored-v1') { throw 'Update AInbox to anchored-v1. No legacy-link or standalone fallback is allowed.' }
            $known = $null
            try { $known = Invoke-ScreenshotJson @{ Uri = $statusUri; Headers = $headers; WebSession = $session; TimeoutSec = 20 } }
            catch { if (-not $_.Exception.Response -or [int]$_.Exception.Response.StatusCode -ne 404) { throw } }
            if ($known) {
                if (-not $known.binding) { throw 'This requestId belongs to a legacy/standalone record. Its status is preserved; do not silently rebind or create a replacement ID.' }
                if ($known.binding.sessionId -cne $SessionId -or ($AnchorMessageId -and $known.binding.anchorMessageId -cne $AnchorMessageId)) { throw 'The saved binding differs. Inspect the same requestId; no rebind is allowed.' }
                $AnchorMessageId = [string]$known.binding.anchorMessageId
            } elseif (-not $AnchorMessageId) {
                $AnchorMessageId = Get-ScreenshotAnchor -SessionId $SessionId -RequestId $RequestId -HelperPath $PSCommandPath
            }
        }
        $upload = $Origin + '/admin/telegram/screenshots?requestId=' + $RequestId + '&revision=' + [Uri]::EscapeDataString($settings.revision)
        if ($SessionId) { $upload += '&sessionId=' + [Uri]::EscapeDataString($SessionId) }
        if ($AnchorMessageId) { $upload += '&anchorMessageId=' + [Uri]::EscapeDataString($AnchorMessageId) }
        Write-Verbose 'AInbox: admitting the PNG with the stable request ID.'
        $result = Invoke-ScreenshotJson @{ Uri = $upload; Method = 'Post'; Headers = $headers; WebSession = $session; ContentType = 'image/png'; InFile = $path; TimeoutSec = 20 }
        Write-Verbose 'AInbox: observing delivery; no upload/send retries.'
        # Waiting observes the saved job. It never retries sendDocument or the upload.
        $deadline = [DateTimeOffset]::UtcNow.AddSeconds(90)
        while ($Standalone -and $result.state -in @('pending', 'sending') -and [DateTimeOffset]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 500
            $result = Invoke-ScreenshotJson @{ Uri = $statusUri; Headers = $headers; WebSession = $session; TimeoutSec = 20 }
        }
    }
    # Compatibility metadata is never a user-facing attachment URL, even for an
    # old staged record inspected through StatusOnly.
    $result.PSObject.Properties.Remove('attachment')
    if ($ReportPath) {
        $report = [IO.Path]::GetFullPath($ReportPath)
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($report)) | Out-Null
        ConvertTo-ScreenshotJson $result | Set-Content -LiteralPath $report -Encoding UTF8
    }
    ConvertTo-ScreenshotJson $result
    if (-not $StatusOnly -and $SessionId -and $result.state -in @('staged', 'pending', 'sending', 'sent')) {
        if (-not $result.binding -or $result.binding.sessionId -cne $SessionId -or $result.binding.anchorMessageId -cne $AnchorMessageId) { throw 'Admission returned no matching exact binding.' }
        # No marker belongs in the final answer. staged is NOT delivery/read.
    } elseif (-not $StatusOnly -and $result.state -ne 'sent') { throw ('Not confirmed sent: ' + $result.state + '. Check the same requestId; do not create an automatic retry with a new ID.') }
} finally {
    $html = $null; $match = $null
    if ($grantFile -and (Test-Path -LiteralPath $grantFile)) { Remove-Item -LiteralPath $grantFile -Force }
    [IO.Directory]::Delete($directory)
    try { Invoke-WebRequest -UseBasicParsing -Uri ($Origin + '/admin/lock') -Method Post -Headers $headers -WebSession $session -TimeoutSec 5 | Out-Null } catch { }
}
