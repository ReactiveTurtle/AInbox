param(
    [Parameter(Mandatory=$true)][ValidateSet('Init','Status','Bot','Register','Pair','Poll','Confirm','Enable','Pause','Once','Run')][string]$Action,
    [Parameter(Mandatory=$true)][string]$Executable,
    [string]$StateDirectory=(Join-Path $env:LOCALAPPDATA 'AInboxTelegramConsumer'),
    [string]$Core='http://127.0.0.1:5220/'
)
$ErrorActionPreference='Stop'
if(-not [IO.Path]::IsPathRooted($Executable) -or -not (Test-Path -LiteralPath $Executable -PathType Leaf)){throw 'Choose the absolute path of a verified ainbox-telegram.exe.'}
if([IO.Path]::GetFileName($Executable) -ne 'ainbox-telegram.exe'){throw 'Expected ainbox-telegram.exe.'}
$StateDirectory=[IO.Path]::GetFullPath($StateDirectory).TrimEnd([IO.Path]::DirectorySeparatorChar)
foreach($value in @($Executable,$StateDirectory,$Core)){if($value -match '["\x00-\x1f]'){throw 'Invalid path/origin characters.'}}
for($current=$StateDirectory;$current;$current=[IO.Path]::GetDirectoryName($current)){
    if((Test-Path -LiteralPath $current) -and ((Get-Item -LiteralPath $current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'State directory must not traverse links/junctions.'}
}
if(-not (Test-Path -LiteralPath $StateDirectory)){
    if($Action -ne 'Init'){throw 'Run Init explicitly first.'}
    [void][IO.Directory]::CreateDirectory($StateDirectory)
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl=New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
    $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
    Set-Acl -LiteralPath $StateDirectory -AclObject $acl
}
$commands=@{Init='init';Status='status';Bot='bot';Register='register';Pair='pair';Poll='poll-pair';Confirm='confirm';Enable='enable';Pause='pause';Once='run-once';Run='run'}
$arguments=@('--state-dir',$StateDirectory,$commands[$Action])
if($Action -eq 'Init'){$arguments+=@($Core)}
if($Action -eq 'Pair'){
    if((Read-Host 'Other polling clients for this bot are stopped. Type YES to confirm ownership') -cne 'YES'){throw 'Polling ownership not confirmed.'}
    $arguments+=@('--polling-ownership-confirmed')
}
if($Action -eq 'Confirm'){
    $statusText=& $Executable --state-dir $StateDirectory status
    if($LASTEXITCODE -ne 0){throw 'Cannot read local candidate.'}
    $status=$statusText|ConvertFrom-Json
    if(-not $status.candidate -or -not $status.pairingId){throw 'No fresh candidate. Run Pair and Poll first.'}
    Write-Host ('Recipient: {0}; user={1}; private chat={2}' -f $status.candidate.name,$status.candidate.userId,$status.candidate.chatId)
    if((Read-Host 'This is your recipient. Type YES to confirm') -cne 'YES'){throw 'Recipient not confirmed.'}
    $arguments+=@([string]$status.pairingId,[string]$status.candidate.userId,[string]$status.candidate.chatId)
}
if($Action -ne 'Bot'){
    & $Executable @arguments
    exit $LASTEXITCODE
}
$secure=Read-Host 'BotFather token (hidden input; never send it to the agent)' -AsSecureString
$pointer=[IntPtr]::Zero
$process=$null
try {
    $pointer=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    $plain=[Runtime.InteropServices.Marshal]::PtrToStringBSTR($pointer)
    $arguments+=@('--token-stdin')
    $start=New-Object Diagnostics.ProcessStartInfo
    $start.FileName=$Executable
    $start.Arguments=($arguments|ForEach-Object {'"'+$_+'"'}) -join ' '
    $start.UseShellExecute=$false;$start.CreateNoWindow=$true
    $start.RedirectStandardInput=$true;$start.RedirectStandardOutput=$true;$start.RedirectStandardError=$true
    $start.StandardOutputEncoding=[Text.Encoding]::UTF8;$start.StandardErrorEncoding=[Text.Encoding]::UTF8
    $process=New-Object Diagnostics.Process
    $process.StartInfo=$start
    [void]$process.Start()
    $process.StandardInput.WriteLine($plain)
    $process.StandardInput.Close()
    $plain=$null
    $stdout=$process.StandardOutput.ReadToEndAsync();$stderr=$process.StandardError.ReadToEndAsync()
    $process.WaitForExit()
    Write-Output $stdout.Result
    if($stderr.Result){Write-Warning $stderr.Result}
    $code=$process.ExitCode
}finally {
    $plain=$null
    if($pointer -ne [IntPtr]::Zero){[Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer)}
    if($process){$process.Dispose()}
    $secure.Dispose()
}
exit $code
