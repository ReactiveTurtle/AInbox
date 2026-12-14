param([Parameter(Mandatory=$true)][string]$TodoGraphDirectory)
$ErrorActionPreference = 'Stop'
if (-not $env:AINBOX_TEST_DATABASE_URL -or -not $env:BOY_SCOUT_VERIFY_SESSION) { throw 'Use the authorized verify wrapper and dedicated test database.' }
$oldUrl = $env:AINBOX_NATIVE_FIXTURE_URL
$oldPassword = $env:AINBOX_NATIVE_FIXTURE_PASSWORD
$oldSource = $env:AINBOX_TODOGRAPH_SOURCE
$oldState = $env:XDG_STATE_HOME
$process = $null
$root = Join-Path $env:LOCALAPPDATA ('Temp/opencode/workshop-native-permissions-' + [Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($root) | Out-Null
$bytes = New-Object byte[] 32
$random = [Security.Cryptography.RandomNumberGenerator]::Create()
$random.GetBytes($bytes)
$password = [Convert]::ToBase64String($bytes)
$random.Dispose()
$listener = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$listener.Stop()
$url = 'http://127.0.0.1:' + $port + '/'
try {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = (Get-Command opencode -CommandType Application | Select-Object -First 1).Source
    $start.Arguments = 'serve --hostname 127.0.0.1 --port ' + $port
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables['OPENCODE_DB'] = Join-Path $root 'native.db'
    $start.EnvironmentVariables['OPENCODE_PASSWORD'] = $password
    $start.EnvironmentVariables['XDG_STATE_HOME'] = Join-Path $root 'state'
    $process = [Diagnostics.Process]::Start($start)
    # Standalone prints its password; discard its output instead of writing it to a log.
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    $header = @{ Authorization = 'Basic ' + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('opencode:' + $password)) }
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    $info = $null
    while ([DateTime]::UtcNow -lt $deadline -and -not $process.HasExited) {
        try { $info = Invoke-RestMethod -Uri ($url + 'api/info') -Headers $header -TimeoutSec 1; break } catch { Start-Sleep -Milliseconds 200 }
    }
    if (-not $info -or $info.pid -ne $process.Id -or -not ([string]$info.version).StartsWith('2.')) { throw 'Private native service did not pass its identity/readiness check. No shared-server fallback.' }
    $state = Join-Path $root 'state'
    $registration = Join-Path $state 'opencode/service.json'
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($registration)) | Out-Null
    [IO.File]::WriteAllText($registration, (@{ id=[Guid]::NewGuid().ToString('N'); version=[string]$info.version; pid=[int]$info.pid; url=$url; password=$password } | ConvertTo-Json))
    $env:XDG_STATE_HOME = $state
    $env:AINBOX_NATIVE_FIXTURE_URL = $url
    $env:AINBOX_NATIVE_FIXTURE_PASSWORD = $password
    $env:AINBOX_TODOGRAPH_SOURCE = [IO.Path]::GetFullPath($TodoGraphDirectory)
    cargo test --locked --test native_permissions_live -- --ignored --nocapture
    $code = $LASTEXITCODE
    exit $code
} finally {
    $env:AINBOX_NATIVE_FIXTURE_URL = $oldUrl
    $env:AINBOX_NATIVE_FIXTURE_PASSWORD = $oldPassword
    $env:AINBOX_TODOGRAPH_SOURCE = $oldSource
    $env:XDG_STATE_HOME = $oldState
    if ($null -ne $process) {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
    # Delete only the generated credential-bearing fixture registration; preserve test DB/evidence.
    $registration = Join-Path $root 'state/opencode/service.json'
    if (Test-Path -LiteralPath $registration) { Remove-Item -LiteralPath $registration }
    $password = $null
}
