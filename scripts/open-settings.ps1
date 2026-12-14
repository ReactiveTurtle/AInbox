param([string]$Origin = 'http://127.0.0.1:5218', [string]$ExecutablePath)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$uri = [Uri]$Origin
if ($uri.Scheme -ne 'http' -or $uri.Host -ne '127.0.0.1' -or $uri.IsDefaultPort -or $uri.UserInfo -or $uri.Query -or $uri.Fragment -or $Origin.EndsWith('/') -or $uri.AbsolutePath -ne '/') { throw 'Select http://127.0.0.1:port without trailing slash.' }
$chrome = @((Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'), (Join-Path ${env:ProgramFiles(x86)} 'Google\Chrome\Application\chrome.exe'), (Join-Path $env:LOCALAPPDATA 'Google\Chrome\Application\chrome.exe')) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $chrome) { throw 'Google Chrome is not installed; no other browser was started.' }
$executable = if ($ExecutablePath) { (Resolve-Path -LiteralPath $ExecutablePath -ErrorAction Stop).Path } else { Join-Path $root 'target/debug/ainbox.exe' }
if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) { throw 'The selected AInbox executable does not exist.' }
$listeners = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $uri.Port -State Listen -ErrorAction Stop)
if ($listeners.Count -ne 1) { throw 'A single owned AInbox listener is required before granting settings access.' }
$server = Get-CimInstance Win32_Process -Filter ('ProcessId = ' + $listeners[0].OwningProcess)
if (-not $server -or $server.ExecutablePath -ne $executable) { throw 'The selected port is not served by this AInbox executable.' }
$owner = Invoke-CimMethod -InputObject $server -MethodName GetOwnerSid
if ($owner.ReturnValue -ne 0 -or $owner.Sid -ne [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) { throw 'The selected AInbox process is not owned by this Windows user.' }
$directory = Join-Path $env:LOCALAPPDATA ('AInbox\grants\' + [Guid]::NewGuid().ToString('N'))
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = New-Object Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.SetOwner($sid)
$rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
$acl.AddAccessRule($rule)
# No secret exists until the newly created directory has its private ACL.
[IO.Directory]::CreateDirectory($directory) | Out-Null
try {
    Set-Acl -LiteralPath $directory -AclObject $acl
    $file = Join-Path $directory 'open.html'
    & $executable admin prepare $Origin $file
    if ($LASTEXITCODE -ne 0) { throw 'Local settings grant failed.' }
    Start-Process -FilePath $chrome -ArgumentList @('--start-maximized', ('"' + ([Uri]$file).AbsoluteUri + '"')) | Out-Null
    & $executable admin wait $Origin
    if ($LASTEXITCODE -ne 0) { throw 'Chrome did not consume the local grant before it expired. Run the script again.' }
    Write-Host 'Chrome consumed the local grant for settings and personal Inbox entries. Permission expires after 30 minutes or a service restart.'
} finally {
    if ($file -and (Test-Path -LiteralPath $file)) { Remove-Item -LiteralPath $file -Force }
    [IO.Directory]::Delete($directory)
}
