param([Parameter(Mandatory=$true)][string]$Output)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
if(Test-Path -LiteralPath $Output){throw 'Use a new evidence directory'}
$root=Split-Path -Parent $PSScriptRoot
$info=(& opencode api get /api/info 2>$null|Out-String)|ConvertFrom-Json
if($LASTEXITCODE -ne 0 -or $info.pid -ne 60404){throw 'Existing server identity changed; no restart'}
$projects=@()
foreach($directory in @($root,'D:/Projects/boy-scout')){
 $header='x-opencode-directory: '+[Uri]::EscapeDataString($directory)
 $location=(& opencode api get /api/location --header $header 2>$null|Out-String)|ConvertFrom-Json
 if($LASTEXITCODE -ne 0 -or [IO.Path]::GetFullPath($location.directory) -ine [IO.Path]::GetFullPath($directory)){throw 'Exact project scope unavailable'}
 $page=(& opencode api get /api/plugin --header $header 2>$null|Out-String)|ConvertFrom-Json
 $plugins=@($page.data|Where-Object id -eq 'ainbox')
 if($LASTEXITCODE -ne 0 -or $plugins.Count -ne 1 -or $plugins[0].state.status -ne 'active' -or $plugins[0].source.path -notmatch 'r023-listener-upgrade-20261223$'){throw 'Expected active new plugin unavailable in an addressed project'}
 $projects+=@{directory=$directory;package=$plugins[0].source.path;state=$plugins[0].state.status}
}
$session=$env:OPENCODE_SESSION_ID
if($session -cnotmatch '^ses_[a-zA-Z0-9_-]+$'){throw 'Exact current session unavailable; no latest-session fallback'}
$header='x-opencode-directory: '+[Uri]::EscapeDataString($root)
$body=@{input=@{sessionID=$session}}|ConvertTo-Json -Compress
$watch=(& opencode api post /api/rpc/ainbox.watch/getWatch --header $header --data $body 2>$null|Out-String)|ConvertFrom-Json
if($LASTEXITCODE -ne 0 -or $watch.output.sessionID -cne $session -or $watch.output.mode -notin @('inherit','on','off')){throw 'Addressed current session state unavailable'}
[void][IO.Directory]::CreateDirectory($Output)
$result=@{status='passed';serverPid=$info.pid;openCodeRestarted=$false;projects=$projects;currentWatch=$watch.output;modelCalls=0;watchSetCalls=0;uiInAllExistingClientsProven=$false}
$result|ConvertTo-Json -Depth 6|Set-Content (Join-Path $Output 'receipt.json')
$result|ConvertTo-Json -Depth 6
