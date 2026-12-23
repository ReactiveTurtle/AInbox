param(
    [Parameter(Mandatory = $true)]
    [System.Management.Automation.PSCredential]$AdminCredential
)

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'This local PostgreSQL bootstrap requires Windows DPAPI.' }
$psql = 'C:\Program Files\PostgreSQL\18\bin\psql.exe'
if (-not (Test-Path -LiteralPath $psql)) { throw 'The selected PostgreSQL 18 client is unavailable.' }
$directory = Join-Path $env:LOCALAPPDATA 'AInbox'
$settingsPath = Join-Path $directory 'database.json'
$credentialPath = Join-Path $directory 'database.credential.clixml'
if ((Test-Path -LiteralPath $settingsPath) -or (Test-Path -LiteralPath $credentialPath)) {
    throw 'An AInbox profile already exists; nothing was overwritten. Inspect its ownership/status before retrying.'
}

function Invoke-AInboxAdminSql {
    param([string]$Sql)
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = $psql
    $start.Arguments = '-X --host=127.0.0.1 --port=5433 --username=' + $AdminCredential.UserName +
        ' --dbname=postgres --no-password --no-align --tuples-only --set=ON_ERROR_STOP=1 --set=VERBOSITY=sqlstate'
    # Role and connection passwords are never command arguments or files in the repository.
    if ($AdminCredential.UserName -notmatch '^[a-zA-Z_][a-zA-Z0-9_]*$') { throw 'Provide a simple authorized administrative role name.' }
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.EnvironmentVariables['PGPASSWORD'] = $AdminCredential.GetNetworkCredential().Password
    try {
        $process = [System.Diagnostics.Process]::Start($start)
        $process.StandardInput.WriteLine($Sql)
        $process.StandardInput.Close()
        $outputTask = $process.StandardOutput.ReadToEndAsync()
        $errorTask = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        $output = $outputTask.GetAwaiter().GetResult()
        $null = $errorTask.GetAwaiter().GetResult()
        if ($process.ExitCode -ne 0) { throw 'AInbox administrative SQL failed; credential-bearing details suppressed. No existing resource was reset.' }
        $output.Trim()
    } finally {
        $start.EnvironmentVariables.Remove('PGPASSWORD')
        if ($null -ne $process) { $process.Dispose() }
    }
}

$preflight = Invoke-AInboxAdminSql @'
SELECT json_build_object(
 'allowed', (SELECT (rolcreatedb AND rolcreaterole) OR rolsuper FROM pg_roles WHERE rolname=current_user),
 'occupied', EXISTS(SELECT 1 FROM pg_database WHERE datname IN ('ainbox','ainbox_test'))
     OR EXISTS(SELECT 1 FROM pg_roles WHERE rolname='ainbox_app'));
'@ | ConvertFrom-Json
if (-not $preflight.allowed) { throw 'The authorized administrative role cannot create AInbox databases/role.' }
if ($preflight.occupied) { throw 'A selected database or role already exists; existing data/passwords were left untouched.' }

$bytes = New-Object byte[] 32
$random = [System.Security.Cryptography.RandomNumberGenerator]::Create()
try { $random.GetBytes($bytes) } finally { $random.Dispose() }
$password = -join ($bytes | ForEach-Object { $_.ToString('x2') })
$credential = [System.Management.Automation.PSCredential]::new('ainbox_app', (ConvertTo-SecureString $password -AsPlainText -Force))
[System.IO.Directory]::CreateDirectory($directory) | Out-Null
$credential | Export-Clixml -LiteralPath $credentialPath
$acl = Get-Acl -LiteralPath $credentialPath
$acl.SetAccessRuleProtection($true, $false)
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
$rule = New-Object System.Security.AccessControl.FileSystemAccessRule($identity, 'FullControl', 'Allow')
$acl.AddAccessRule($rule)
Set-Acl -LiteralPath $credentialPath -AclObject $acl
$settings = [ordered]@{ status = 'Provisioning'; host = '127.0.0.1'; port = 5433; database = 'ainbox'; testDatabase = 'ainbox_test'; role = 'ainbox_app' }
$settings | ConvertTo-Json | Set-Content -LiteralPath $settingsPath -Encoding UTF8
try {
    # The generated application password is hex; no external value is interpolated into DDL.
    $sql = "CREATE ROLE ainbox_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD '$password';`n" +
        "CREATE DATABASE ainbox OWNER ainbox_app TEMPLATE template0 ENCODING 'UTF8';`n" +
        "CREATE DATABASE ainbox_test OWNER ainbox_app TEMPLATE template0 ENCODING 'UTF8';`n" +
        "REVOKE ALL ON DATABASE ainbox FROM PUBLIC;`nREVOKE ALL ON DATABASE ainbox_test FROM PUBLIC;"
    $null = Invoke-AInboxAdminSql $sql
    $settings.status = 'Ready'
    $settings | ConvertTo-Json | Set-Content -LiteralPath $settingsPath -Encoding UTF8
    Write-Host 'Created only ainbox, ainbox_test and the restricted ainbox_app role.'
    Write-Host ('Application credential protected with Windows DPAPI: ' + $credentialPath)
} finally {
    $password = $null
    $sql = $null
    [Array]::Clear($bytes, 0, $bytes.Length)
}
