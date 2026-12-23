param([Parameter(Mandatory=$true)][string]$Output)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$session=$env:OPENCODE_SESSION_ID
if($session -cnotmatch '^ses_[a-zA-Z0-9_-]+$'){throw 'Exact current session unavailable'}
if(Test-Path -LiteralPath $Output){throw 'Use a new evidence directory'}
$root=Split-Path -Parent $PSScriptRoot
$running=(& opencode service status 2>$null|Out-String).Trim()
if($LASTEXITCODE -ne 0){throw 'Existing service unavailable; no client started'}
$uri=$null
if(-not [Uri]::TryCreate($running,[UriKind]::Absolute,[ref]$uri) -or -not $uri.IsLoopback){throw 'Unexpected endpoint'}
$raw=(& opencode api get ('/api/session/'+$session) 2>$null|Out-String)
if($LASTEXITCODE -ne 0){throw 'Current session metadata unavailable'}
$info=($raw|ConvertFrom-Json).data
if($info.id -cne $session -or [IO.Path]::GetFullPath($info.location.directory) -cne [IO.Path]::GetFullPath($root)){throw 'Current session/location mismatch'}
[void][IO.Directory]::CreateDirectory($Output)
$Output=[IO.Path]::GetFullPath($Output)
$title='AInbox-watch-current-'+[guid]::NewGuid().ToString('N')
$binary=(Get-Command opencode -CommandType Application|Select-Object -First 1).Source
function Quote([string]$value){$value.Replace("'","''")}
$launch=Join-Path $Output 'launch.ps1'
@"
Set-Location '$(Quote $root)'
Remove-Item Env:BOY_SCOUT_VERIFY_SESSION -ErrorAction SilentlyContinue
& '$(Quote $binary)' --session '$session' '$(Quote $root)'
exit `$LASTEXITCODE
"@|Set-Content -LiteralPath $launch
try{
  & (Join-Path $PSScriptRoot 'check-watch-hover-window.ps1') -LaunchScript $launch -Directory $root -Title $title -Output $Output -ReadOnly -ExpectedStatusPattern 'AInbox\s*·\s*(Наследовать|Уведомлять|Не уведомлять)'
 Add-Type -AssemblyName System.Drawing
 $image=[Drawing.Bitmap]::new((Join-Path $Output 'loaded.png'))
 try{
  $left=[int]($image.Width*0.82)
  $crop=$image.Clone([Drawing.Rectangle]::new($left,0,$image.Width-$left,$image.Height),$image.PixelFormat)
  try{$crop.Save((Join-Path $Output 'sidebar.png'),[Drawing.Imaging.ImageFormat]::Png)}finally{$crop.Dispose()}
 }finally{$image.Dispose()}
 @{status='passed';sessionID=$session;directory=$root;ownAdditionalClient=$true;serviceRestarted=$false;modelCalls=0;watchSetCalls=0;realTelegramCalls=0}|ConvertTo-Json|Set-Content (Join-Path $Output 'current-session-receipt.json')
}finally{
 & (Join-Path $PSScriptRoot 'check-watch-hover-window.ps1') -Title $title -Output $Output -Close
}
