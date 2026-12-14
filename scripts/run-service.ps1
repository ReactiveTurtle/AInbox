param(
    [ValidatePattern('^127\.0\.0\.1:[0-9]+$')]
    [string]$Address = '127.0.0.1:5218'
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ainbox-database.ps1')
$root = Split-Path -Parent $PSScriptRoot
$executable = Join-Path $root 'target\debug\ainbox.exe'
if (-not (Test-Path -LiteralPath $executable)) { throw 'Build AInbox first: cargo build --locked.' }
$start = New-Object System.Diagnostics.ProcessStartInfo
$start.FileName = $executable
$start.Arguments = 'serve ' + $Address
$start.WorkingDirectory = $root
$start.UseShellExecute = $false
$start.EnvironmentVariables['AINBOX_LOG_DIRECTORY'] = Join-Path $env:LOCALAPPDATA 'AInbox\logs'
$start.EnvironmentVariables['AINBOX_DATABASE_URL'] = Get-AInboxDatabaseConnection
$start.EnvironmentVariables['AINBOX_TELEGRAM_TEXT_PUBLISHER'] = 'todograph'
$start.EnvironmentVariables['AINBOX_COMPLETION_REPLY_CONSUMER'] = 'todograph'
$start.EnvironmentVariables['AINBOX_NATIVE_PERMISSION_CONSUMER'] = 'todograph'
$state = (& opencode debug paths state).Trim()
if ($LASTEXITCODE -eq 0) {
  if (Test-Path (Join-Path $state 'service.json')) {
    $registration = Get-Content (Join-Path $state 'service.json') -Raw | ConvertFrom-Json
    if ($registration.url -and ([Uri]$registration.url).IsLoopback) {
        $start.EnvironmentVariables['AINBOX_LOCAL_URL'] = [string]$registration.url
        $start.EnvironmentVariables['AINBOX_LOCAL_PASSWORD'] = [string]$registration.password
    }
  }
}
$ui = Join-Path $root 'web\dist\ainbox-web\browser'
if (Test-Path -LiteralPath (Join-Path $ui 'index.html')) { $start.EnvironmentVariables['AINBOX_UI_DIR'] = $ui }
try {
    $process = [System.Diagnostics.Process]::Start($start)
    Write-Host ('AInbox child PID: ' + $process.Id)
    $process.WaitForExit()
    exit $process.ExitCode
} finally {
    $start.EnvironmentVariables.Remove('AINBOX_DATABASE_URL')
    $start.EnvironmentVariables.Remove('AINBOX_LOG_DIRECTORY')
    $start.EnvironmentVariables.Remove('AINBOX_UI_DIR')
    $start.EnvironmentVariables.Remove('AINBOX_LOCAL_URL')
    $start.EnvironmentVariables.Remove('AINBOX_LOCAL_PASSWORD')
    $start.EnvironmentVariables.Remove('AINBOX_TELEGRAM_TEXT_PUBLISHER')
    $start.EnvironmentVariables.Remove('AINBOX_COMPLETION_REPLY_CONSUMER')
    $start.EnvironmentVariables.Remove('AINBOX_NATIVE_PERMISSION_CONSUMER')
    if ($null -ne $process) { $process.Dispose() }
}
