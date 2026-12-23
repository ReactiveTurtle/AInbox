param(
 [Parameter(Mandatory=$true)][string]$CoreEvidence,
 [Parameter(Mandatory=$true)][string]$UiEvidence,
 [Parameter(Mandatory=$true)][ValidatePattern('^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$')][string]$PluginName
)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'ainbox-build-cache.ps1')
$core=Get-Content (Join-Path $CoreEvidence 'receipt.json') -Raw|ConvertFrom-Json
$ui=Get-Content (Join-Path $UiEvidence 'receipt.json') -Raw|ConvertFrom-Json
if($core.status -notin @('passed','checks-passed-with-format-baseline') -or $core.scope -ne 'minimum-telegram-reply-through-core-and-node-runtime' -or -not @($core.phases|Where-Object {$_.name -eq 'build' -and $_.exit -eq 0}).Count){throw 'Minimum reply verification/build evidence required'}
if($ui.status -ne 'passed' -or -not $ui.assetHashes){throw 'Successful visible Chrome evidence required'}
if(Test-Path (Join-Path $root ('artifacts/opencode-staging/'+$PluginName))){throw 'Frozen plugin destination already exists'}
$inputs=@($core.inputHashes)+@($ui.inputHashes)
function Assert-Inputs {
 foreach($input in $inputs){if((Get-FileHash -LiteralPath (Join-Path $root $input.path)).Hash -ne $input.sha256){throw "Verified input changed: $($input.path)"}}
}
Assert-Inputs
$output=Join-Path $root ('artifacts/minimum-reply-candidate/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$leaves=@('ainbox-telegram.exe','ainbox_telegram.pdb','ainbox-telegram.d','ainbox-telegram.pdb','libainbox_telegram.rlib','libainbox_telegram.d')
$saved=@{}
foreach($name in @('CARGO_TARGET_DIR','CARGO_BUILD_BUILD_DIR')){$saved[$name]=[Environment]::GetEnvironmentVariable($name)}
$owned=$false
$result=[ordered]@{status='failed';installed=$false;workingDataTouched=$false;modelCalls=0;realTelegramCalls=0;coreEvidence=$CoreEvidence;uiEvidence=$UiEvidence;inputHashes=$inputs;preserved=@();phases=@()}
function Copy-Checked([string]$Source,[string]$Destination){
 $hash=(Get-FileHash -LiteralPath $Source).Hash
 [void][IO.Directory]::CreateDirectory((Split-Path -Parent $Destination))
 [IO.File]::Copy($Source,$Destination,$false)
 if((Get-FileHash -LiteralPath $Source).Hash -ne $hash -or (Get-FileHash -LiteralPath $Destination).Hash -ne $hash){throw 'Candidate copy changed'}
 $result.preserved+=@{path=$Destination;sha256=$hash}
}
function Phase([string]$Name,[scriptblock]$Command){
 & $Command *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code}
 Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try {
 $env:CARGO_TARGET_DIR=Join-Path $root 'artifacts/choices-target'
 $env:CARGO_BUILD_BUILD_DIR=$env:CARGO_TARGET_DIR
 foreach($leaf in @('ainbox.exe','ainbox.pdb')){
  $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
  if(Test-Path -LiteralPath $source){Copy-Checked $source (Join-Path $output ('core/'+$leaf))}
 }
 if(-not (Test-Path (Join-Path $output 'core/ainbox.exe'))){throw 'Verified core candidate absent'}
 foreach($asset in $ui.assetHashes){
  if([IO.Path]::IsPathRooted($asset.path) -or $asset.path -match '(^|[\\/])\.\.([\\/]|$)'){throw 'Invalid UI asset path'}
  $source=Join-Path $ui.assets $asset.path
  if((Get-FileHash -LiteralPath $source).Hash -ne $asset.sha256){throw 'Verified Angular asset changed'}
  Copy-Checked $source (Join-Path $output ('ui/'+$asset.path))
 }
 foreach($leaf in $leaves){if(Test-Path (Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf))){throw 'Pre-existing adapter build artifact preserved; inspect before overwrite'}}
 $owned=$true
 Phase adapterBuild {cargo build --offline --locked --no-default-features -p ainbox-telegram --bin ainbox-telegram}
 Phase adapterHelp {& (Join-Path $env:CARGO_TARGET_DIR 'debug/ainbox-telegram.exe') --help}
 Phase coreHelp {& (Join-Path $output 'core/ainbox.exe') --help}
 Phase pluginStage {& ./scripts/stage-opencode-plugin.ps1 -Name $PluginName}
 $result.plugin=Join-Path $root ('artifacts/opencode-staging/'+$PluginName)
 $result.pluginHashes=@(Get-ChildItem -LiteralPath $result.plugin -Recurse -File|ForEach-Object {@{path=[IO.Path]::GetRelativePath($result.plugin,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 Assert-Inputs
 $result.status='staged-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally {
 try {
  if($owned){foreach($leaf in $leaves){
   $source=Join-Path $env:CARGO_TARGET_DIR ('debug/'+$leaf)
   if(Test-Path -LiteralPath $source){Copy-Checked $source (Join-Path $output ('adapter/'+$leaf));[IO.File]::Delete($source)}
  }}
 }catch{$result.status='failed';$result.preservationError=$_.Exception.Message;Write-Warning $_.Exception.Message}
 foreach($name in $saved.Keys){[Environment]::SetEnvironmentVariable($name,$saved[$name])}
 Pop-Location
 Invoke-AInboxPostCheckCleanup -Name choices-target
 $result.finished=[datetimeoffset]::UtcNow.ToString('o')
 $result|ConvertTo-Json -Depth 7|Set-Content (Join-Path $output 'receipt.json')
 Write-Host "Candidate evidence: $output"
}
if($result.status -ne 'staged-not-installed'){exit 1}
