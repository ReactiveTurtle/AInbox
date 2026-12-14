param(
    [Parameter(Mandatory=$true)][string]$Candidate,
    [Parameter(Mandatory=$true)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ExpectedSha256,
    [Parameter(Mandatory=$true)][int]$ExpectedProcessId
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$installed = Join-Path $root 'target\debug\ainbox.exe'
$candidatePath = [IO.Path]::GetFullPath($Candidate)
if ($candidatePath -eq $installed) { throw 'Build the candidate separately; do not overwrite the running binary.' }
if ((Get-FileHash -LiteralPath $candidatePath -Algorithm SHA256).Hash -ne $ExpectedSha256) { throw 'Candidate changed after verification.' }
$data = Join-Path $env:LOCALAPPDATA 'AInbox'
[IO.Directory]::CreateDirectory($data) | Out-Null
$maintenance = [IO.File]::Open((Join-Path $data 'service-update.lock'), [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
try {
    $owner = Get-CimInstance Win32_Process -Filter "ProcessId=$ExpectedProcessId"
    if (-not $owner -or $owner.ExecutablePath -ne $installed -or $owner.CommandLine -notmatch '"?\s+serve\s+127\.0\.0\.1:5218\s*$') {
        throw 'The expected process is not this installation serving 127.0.0.1:5218; nothing stopped.'
    }
    $parent = Get-CimInstance Win32_Process -Filter "ProcessId=$($owner.ParentProcessId)"
    if (-not $parent -or $parent.CommandLine -notlike ('*' + (Join-Path $PSScriptRoot 'run-service.ps1') + '*')) {
        throw 'The service was not launched by this installation run-service.ps1; nothing stopped.'
    }
    $process = Get-Process -Id $ExpectedProcessId
    if ([Math]::Abs(($process.StartTime.ToUniversalTime() - $owner.CreationDate.ToUniversalTime()).TotalSeconds) -gt 1) { throw 'Process identity changed.' }
    $backup = Join-Path $root ('artifacts\service-log-update-' + [Guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($backup) | Out-Null
    Copy-Item -LiteralPath $installed -Destination (Join-Path $backup 'ainbox.previous.exe')
    Write-Host "Verified owned service PID$ExpectedProcessId and candidate hash. Previous executable retained at $backup"
    # This application currently has no external graceful-stop API. Stop only the
    # verified owned process, wait for exit, then publish; no overlapping poller.
    $process.Kill()
    if (-not $process.WaitForExit(30000)) { throw 'Owned service did not exit; candidate not published.' }
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 5218)
    try { $listener.Start() } finally { $listener.Stop() }
    if ((Get-FileHash -LiteralPath $candidatePath -Algorithm SHA256).Hash -ne $ExpectedSha256) { throw 'Candidate changed; service is stopped, backup retained.' }
    Copy-Item -LiteralPath $candidatePath -Destination $installed
    if ((Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash -ne $ExpectedSha256) { throw 'Published hash mismatch; backup retained.' }
    $started = [datetime]::UtcNow
    $launcher = Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',('"' + (Join-Path $PSScriptRoot 'run-service.ps1') + '"')) -WorkingDirectory $root -WindowStyle Hidden -PassThru
    $deadline = [datetime]::UtcNow.AddSeconds(90)
    do {
        try {
            $health = Invoke-WebRequest -Uri 'http://127.0.0.1:5218/health' -UseBasicParsing -TimeoutSec 3
            if ($health.StatusCode -eq 200) { break }
        } catch { }
        if ($launcher.HasExited) { throw "AInbox launcher exited ($($launcher.ExitCode)); backup: $backup" }
        Start-Sleep -Seconds 1
    } while ([datetime]::UtcNow -lt $deadline)
    if (-not $health -or $health.StatusCode -ne 200) { throw "AInbox not healthy; inspect service logs; backup: $backup" }
    $active = Join-Path $data 'logs\service'
    $read = [IO.File]::Open($active, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
    try {
        $bytes = New-Object byte[] 4096
        $count = $read.Read($bytes, 0, $bytes.Length)
        $marker = [Text.Encoding]::UTF8.GetString($bytes, 0, $count)
    } finally { $read.Dispose() }
    $receipt = [regex]::Match($marker, '(?m)^\[unix:(\d+)\] AInbox: bounded service logging enabled')
    if (-not $receipt.Success -or [datetimeoffset]::FromUnixTimeSeconds([long]$receipt.Groups[1].Value).UtcDateTime -lt $started.AddSeconds(-1)) {
        throw "Healthy service has not confirmed bounded logs; backup: $backup"
    }
    Write-Host "AInbox updated independently; health200 and bounded logging confirmed. Previous executable: $backup"
} finally { $maintenance.Dispose() }
