param(
    [string]$ReportPath,
    [switch]$UseLocalProfile
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previous = [Environment]::GetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', 'Process')
$secret = $null
$plain = $null
$connection = $null
$result = 'Failed'
$code = 1

try {
    if ($UseLocalProfile) {
        . (Join-Path $PSScriptRoot 'ainbox-database.ps1')
        $env:AINBOX_TEST_DATABASE_URL = Get-AInboxDatabaseConnection -TestDatabase
    } else {
        Write-Host 'AInbox: dedicated PostgreSQL test database check.'
        Write-Host 'Creates only the ainbox schema and its own fixture records/keys.'
        Write-Host 'Do not use a shared production database. This script does not create a database or role.'
        Write-Host 'The password is not printed or saved; the connection exists only in this process and its test.'
        Write-Host 'If a dedicated database/role is not ready, cancel with Ctrl+C.'
        $hostName = Read-Host 'PostgreSQL host [127.0.0.1]'
        if ([string]::IsNullOrWhiteSpace($hostName)) { $hostName = '127.0.0.1' }
        if ([Uri]::CheckHostName($hostName) -eq [UriHostNameType]::Unknown) { throw 'Invalid host name.' }
        $portText = Read-Host 'Port [5433]'
        if ([string]::IsNullOrWhiteSpace($portText)) { $portText = '5433' }
        $port = 0
        if (-not [int]::TryParse($portText, [ref]$port) -or $port -lt 1 -or $port -gt 65535) { throw 'Invalid port.' }
        $database = Read-Host 'Dedicated test database [ainbox_test]'
        if ([string]::IsNullOrWhiteSpace($database)) { $database = 'ainbox_test' }
        if ($database -in @('postgres', 'template0', 'template1')) { throw 'A system database cannot be used.' }
        $userName = Read-Host 'Authorized role [ainbox_app]'
        if ([string]::IsNullOrWhiteSpace($userName)) { $userName = 'ainbox_app' }
        $secret = Read-Host 'PostgreSQL password (hidden)' -AsSecureString
        $plain = ([System.Management.Automation.PSCredential]::new($userName, $secret)).GetNetworkCredential().Password
        $ip = $null
        $isIp = [System.Net.IPAddress]::TryParse($hostName, [ref]$ip)
        $loopback = $hostName -eq 'localhost' -or ($isIp -and [System.Net.IPAddress]::IsLoopback($ip))
        $tls = if ($loopback) { 'prefer' } else { 'verify-full' }
        $hostPart = if ($isIp -and $ip.AddressFamily -eq [System.Net.Sockets.AddressFamily]::InterNetworkV6) { "[$hostName]" } else { $hostName }
        $connection = 'postgresql://{0}:{1}@{2}:{3}/{4}?sslmode={5}' -f `
            [Uri]::EscapeDataString($userName), [Uri]::EscapeDataString($plain), $hostPart, $port, [Uri]::EscapeDataString($database), $tls
        $env:AINBOX_TEST_DATABASE_URL = $connection
        $plain = $null
    }
    Push-Location $root
    try {
        & cargo test --locked --test inbox_postgres --test completion_postgres -- --ignored
        $code = $LASTEXITCODE
    } finally { Pop-Location }
    if ($code -eq 0) { $result = 'Passed' }
} catch {
    # Do not print exception objects: client errors can carry connection data.
    Write-Host 'Check failed. Verify the dedicated database, role, port and permission to create the ainbox schema. Connection details were not printed.'
} finally {
    [Environment]::SetEnvironmentVariable('AINBOX_TEST_DATABASE_URL', $previous, 'Process')
    $plain = $null
    $connection = $null
    if ($null -ne $secret) { $secret.Dispose() }
    if ($ReportPath) {
        $fullPath = [System.IO.Path]::GetFullPath($ReportPath)
        [System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($fullPath)) | Out-Null
        @{ result = $result; exitCode = $code; checkedAt = [DateTimeOffset]::UtcNow.ToString('o'); scope = 'Dedicated PostgreSQL fixture only; no Telegram/OpenCode commands' } |
            ConvertTo-Json | Set-Content -LiteralPath $fullPath -Encoding UTF8
    }
}
exit $code
