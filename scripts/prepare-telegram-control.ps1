param(
    [Parameter(Mandatory=$true)][string]$CoreExecutable,
    [Parameter(Mandatory=$true)][string]$AdapterExecutable,
    [Parameter(Mandatory=$true)][string]$StateDirectory,
    [string]$CoreOrigin='http://127.0.0.1:5220',
    [string]$ControlOrigin='http://127.0.0.1:5223',
    [string]$ExpectedCoreSha256,
    [string]$ExpectedAdapterSha256,
    [string]$LauncherPath,
    [string]$StartupDirectory,
    [switch]$Apply,
    [switch]$EnableAutostart,
    [switch]$StartNow
)
$ErrorActionPreference='Stop'
function Explicit-Path([string]$Path){
    if(-not [IO.Path]::IsPathRooted($Path)){throw 'Use absolute application paths'}
    $full=[IO.Path]::GetFullPath($Path)
    for($current=$full;$current;$current=[IO.Path]::GetDirectoryName($current)){
        if((Test-Path -LiteralPath $current) -and ((Get-Item -LiteralPath $current -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Preparation refuses links/junctions'}
    }
    if($full -eq [IO.Path]::GetPathRoot($full)){throw 'A filesystem root is not an adapter directory'}
    return $full.TrimEnd('\')
}
function Check-Origin([string]$Origin){
    $parsed=$null
    if(-not [Uri]::TryCreate($Origin,[UriKind]::Absolute,[ref]$parsed) -or $parsed.Scheme -ne 'http' -or $parsed.Host -ne '127.0.0.1' -or $parsed.UserInfo -ne '' -or $parsed.IsDefaultPort -or $parsed.Port -le 0 -or $parsed.AbsoluteUri -cne ($Origin+'/')){throw 'Use a canonical http://127.0.0.1:port without trailing slash'}
}
function Quote-Argument([string]$Argument){
    if($Argument -match '["\r\n]' -or $Argument.EndsWith('\')){throw 'Unsupported public command argument'}
    return '"'+$Argument+'"'
}
function Invoke-PrivateCli([string]$Executable,[string[]]$Arguments,[string]$Secret){
    $info=New-Object Diagnostics.ProcessStartInfo
    $info.FileName=$Executable
    $info.Arguments=(@($Arguments|ForEach-Object {Quote-Argument $_}) -join ' ')
    $info.UseShellExecute=$false;$info.CreateNoWindow=$true
    $info.RedirectStandardInput=$true;$info.RedirectStandardOutput=$true;$info.RedirectStandardError=$true
    $info.StandardOutputEncoding=[Text.UTF8Encoding]::new($false)
    $info.StandardErrorEncoding=[Text.UTF8Encoding]::new($false)
    foreach($name in @($info.EnvironmentVariables.Keys)){if($name.StartsWith('AINBOX_')){$info.EnvironmentVariables.Remove($name)}}
    $process=New-Object Diagnostics.Process
    $process.StartInfo=$info
    try{
        [void]$process.Start()
        $stdout=$process.StandardOutput.ReadToEndAsync();$stderr=$process.StandardError.ReadToEndAsync()
        $inputPipe=$process.StandardInput.BaseStream
        if($Secret){
            if($Secret -cnotmatch '^ainbox_control_[0-9a-f]{64}$'){throw 'Only an explicitly generated ASCII control key is accepted'}
            $secretBytes=[Text.Encoding]::ASCII.GetBytes($Secret)
            try{$inputPipe.Write($secretBytes,0,$secretBytes.Length);$inputPipe.Flush()}
            finally{[Array]::Clear($secretBytes,0,$secretBytes.Length)}
        }
        $inputPipe.Close()
        if(-not $process.WaitForExit(30000)){
            $process.Kill();$process.WaitForExit()
            throw 'Own CLI timed out; its outcome is unknown. Do not retry preparation automatically.'
        }
        $text=$stdout.GetAwaiter().GetResult();[void]$stderr.GetAwaiter().GetResult()
        if($process.ExitCode -ne 0){throw 'Explicit local CLI preparation failed. Private stdout/stderr were not printed.'}
        try {return ($text|ConvertFrom-Json)}catch{throw 'CLI did not return valid public preparation metadata'}
    }finally{$process.Dispose()}
}

$CoreExecutable=Explicit-Path $CoreExecutable;$AdapterExecutable=Explicit-Path $AdapterExecutable;$StateDirectory=Explicit-Path $StateDirectory
foreach($exe in @($CoreExecutable,$AdapterExecutable)){if(-not (Test-Path -LiteralPath $exe -PathType Leaf)){throw 'Expected existing application executables'}}
Check-Origin $CoreOrigin;Check-Origin $ControlOrigin
if($CoreOrigin -eq $ControlOrigin){throw 'Core and control must have different listeners'}
$metadata=Join-Path (Split-Path -Parent $CoreExecutable) 'telegram-control.json'
if($EnableAutostart -or $StartNow){
    if(-not $LauncherPath){$LauncherPath=Join-Path (Split-Path -Parent $AdapterExecutable) 'start-telegram-adapter.ps1'}
    $LauncherPath=Explicit-Path $LauncherPath
    if(-not (Test-Path -LiteralPath $LauncherPath -PathType Leaf)){throw 'Install the verified native launcher beside the adapter first'}
}
$shortcut=$null
if($EnableAutostart){
    if(-not $StartupDirectory){$StartupDirectory=[Environment]::GetFolderPath('Startup')}
    $StartupDirectory=Explicit-Path $StartupDirectory
    $shortcut=Join-Path $StartupDirectory 'AInbox Telegram.lnk'
}
$result=[ordered]@{applied=$false;core=$CoreExecutable;adapter=$AdapterExecutable;state=$StateDirectory;coreOrigin=$CoreOrigin;controlOrigin=$ControlOrigin;metadataExists=(Test-Path -LiteralPath $metadata);autostartRequested=[bool]$EnableAutostart;autostartPath=$shortcut;autostartCreated=$false;startRequested=[bool]$StartNow;startedLauncherPid=$null;botConfigured=$false;deliveryEnabled=$false}
if(-not $Apply){$result|ConvertTo-Json;return}
foreach($check in @(@{path=$CoreExecutable;hash=$ExpectedCoreSha256},@{path=$AdapterExecutable;hash=$ExpectedAdapterSha256})){
    if($check.hash -notmatch '^[0-9a-fA-F]{64}$' -or (Get-FileHash -LiteralPath $check.path -Algorithm SHA256).Hash -cne $check.hash.ToUpperInvariant()){throw 'Apply requires exact verified executable hashes'}
}
if($result.metadataExists){throw 'Existing core control binding preserved. Inspect status instead of rotating a key or repeating installation.'}
if((Test-Path -LiteralPath $StateDirectory) -and @(Get-ChildItem -LiteralPath $StateDirectory -Force).Count){throw 'Existing nonempty adapter state preserved. Use a fresh explicitly owned state directory.'}
if($shortcut -and (Test-Path -LiteralPath $shortcut)){throw 'Existing autostart entry preserved; inspect instead of overwriting it'}
$key=$null;$bytes=$null
try{
    [void][IO.Directory]::CreateDirectory($StateDirectory)
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl=New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true,$false);$acl.SetOwner($sid)
    $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
    Set-Acl -LiteralPath $StateDirectory -AclObject $acl
    $initial=Invoke-PrivateCli $AdapterExecutable @('--state-dir',$StateDirectory,'init',$CoreOrigin) ''
    if($initial.registration -cne 'notRegistered' -or $null -ne $initial.bot -or $null -ne $initial.recipient -or $null -ne $initial.delivery){throw 'Expected a fresh unconfigured adapter profile; existing data preserved'}
    $bytes=New-Object byte[] 32;$random=[Security.Cryptography.RandomNumberGenerator]::Create()
    try{$random.GetBytes($bytes)}finally{$random.Dispose()}
    $key='ainbox_control_'+[BitConverter]::ToString($bytes).Replace('-','').ToLowerInvariant()
    $binding=Invoke-PrivateCli $AdapterExecutable @('--state-dir',$StateDirectory,'configure-control',$ControlOrigin,'--key-stdin') $key
    if($binding.protocolVersion -ne 1 -or $binding.controlOrigin -cne $ControlOrigin -or $binding.instanceId -notmatch '^[0-9a-f]{64}$'){throw 'Adapter returned an unexpected public binding'}
    $linked=Invoke-PrivateCli $CoreExecutable @('link-telegram-control',$ControlOrigin,$binding.instanceId,'--key-stdin') $key
    if($linked.protocolVersion -ne 1 -or $linked.controlOrigin -cne $ControlOrigin -or $linked.instanceId -cne $binding.instanceId){throw 'Core public binding differs from the prepared adapter'}
    $result.applied=$true;$result.instanceId=$binding.instanceId
    $powershell=Join-Path ([Environment]::GetFolderPath('System')) 'WindowsPowerShell/v1.0/powershell.exe'
    if($EnableAutostart -or $StartNow){
        $arguments=@('-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File',$LauncherPath,'-Executable',$AdapterExecutable,'-StateDirectory',$StateDirectory)
        $quoted=(@($arguments|ForEach-Object {Quote-Argument $_}) -join ' ')
    }
    if($EnableAutostart){
        [void][IO.Directory]::CreateDirectory($StartupDirectory)
        $temporary=Join-Path $StateDirectory ('startup-'+[guid]::NewGuid().ToString('N')+'.lnk')
        try{
            $shell=New-Object -ComObject WScript.Shell
            $link=$shell.CreateShortcut($temporary);$link.TargetPath=$powershell;$link.Arguments=$quoted
            $link.WorkingDirectory=Split-Path -Parent $AdapterExecutable;$link.WindowStyle=7;$link.Save()
            [IO.File]::Move($temporary,$shortcut) # no overwrite; a concurrently created foreign entry is preserved
            $result.autostartCreated=$true
        }finally{if(Test-Path -LiteralPath $temporary){[IO.File]::Delete($temporary)}}
    }
    if($StartNow){
        $started=Start-Process -FilePath $powershell -ArgumentList $quoted -WorkingDirectory (Split-Path -Parent $AdapterExecutable) -WindowStyle Hidden -PassThru
        $result.startedLauncherPid=$started.Id # launch requested, not proof of readiness/delivery
    }
    $result|ConvertTo-Json
}catch{
    $result.error='Preparation did not finish. Preserve partial metadata/OS credentials and inspect before an explicit repair; no automatic retry or rollback.'
    $result.errorCategory=$_.CategoryInfo.Category.ToString()
    $result.errorLine=$_.InvocationInfo.ScriptLineNumber
    $result|ConvertTo-Json
    throw 'Telegram preparation failed. No bot was configured or message sent. No secrets were printed.'
}finally{
    if($bytes){[Array]::Clear($bytes,0,$bytes.Length)}
    $key=$null
}
