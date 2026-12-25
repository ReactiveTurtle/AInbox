param([Parameter(Mandatory=$true)][string]$Evidence)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Evidence=(Resolve-Path -LiteralPath $Evidence).Path
if(-not $Evidence.StartsWith((Join-Path $root 'artifacts/question-feedback')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only task verification evidence accepted'}
$proof=Get-Content (Join-Path $Evidence 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'passed-not-installed' -or @($proof.phases|Where-Object {$_.exit -ne 0}).Count -or -not @($proof.phases|Where-Object {$_.name -eq 'build'}).Count){throw 'Full successful verification required'}
$pluginName='r029-question-feedback-20261224'
$output=Join-Path $root ('artifacts/question-feedback-candidate/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='failed';installed=$false;evidence=$Evidence;preserved=@();phases=@();modelCalls=0;realTelegramCalls=0}
function Phase([string]$PhaseName,[scriptblock]$Action){& $Action *> (Join-Path $output ($PhaseName+'.log'));$code=$LASTEXITCODE;$result.phases+=@{name=$PhaseName;exit=$code};Write-Host "$PhaseName exit=$code";if($code -ne 0){throw "$PhaseName failed"}}
Push-Location $root
try{
 foreach($file in $proof.preserved|Where-Object {$_.path -match '\.(exe|pdb)$'}){
  if((Get-FileHash -LiteralPath $file.path).Hash -cne $file.sha256){throw 'Verified adapter artifact changed'}
  $destination=Join-Path $output ('adapter/'+[IO.Path]::GetFileName($file.path))
  [void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination));[IO.File]::Copy($file.path,$destination,$false)
  if((Get-FileHash -LiteralPath $destination).Hash -cne $file.sha256){throw 'Candidate copy differs'}
  $result.preserved+=@{path=$destination;sha256=$file.sha256}
 }
 if(-not (Test-Path (Join-Path $output 'adapter/ainbox-telegram.exe'))){throw 'Verified executable missing'}
 Phase stage {& ./scripts/stage-opencode-plugin.ps1 -Name $pluginName}
 $result.plugin=Join-Path $root ('artifacts/opencode-staging/'+$pluginName)
 $result.pluginHashes=@(Get-ChildItem -LiteralPath $result.plugin -File -Recurse|ForEach-Object {@{path=[IO.Path]::GetRelativePath($result.plugin,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 $old=Join-Path $root 'artifacts/opencode-staging/r028-question-required-20261224'
 $oldFiles=@(Get-ChildItem -LiteralPath $old -File -Recurse|ForEach-Object {[IO.Path]::GetRelativePath($old,$_.FullName)}|Sort-Object)
 if(Compare-Object @($result.pluginHashes.path|Sort-Object) $oldFiles){throw 'Plugin file list changed'}
 $changed=@($result.pluginHashes|Where-Object {$_.sha256 -cne (Get-FileHash -LiteralPath (Join-Path $old $_.path)).Hash})
 if($changed.Count -ne 1 -or $changed[0].path -cne 'src\question-bridge.mjs'){throw 'Plugin differs outside the question-title change'}
 $result.changedPluginFiles=$changed.path
 Phase loader {& ./scripts/verify-opencode-plugin.ps1 -StagedName $pluginName}
 Phase nativeQuestions {node scripts/probe-opencode-question-api.mjs ((Get-Command opencode -CommandType Application|Select-Object -First 1).Source) --question-callback --omit-required --session-titles --package-root $result.plugin}
 $config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
 $settings=[IO.File]::ReadAllText($config)|ConvertFrom-Json
 $entries=@($settings.plugins|Where-Object {$_.package -match 'opencode-staging/r028-question-required-20261224$'})
 if($entries.Count -ne 1 -or $entries[0].options.enabled -ne $true -or $entries[0].options.coreBaseUrl -cne 'http://127.0.0.1:5220/' -or $entries[0].options.providerPort -ne 6308){throw 'Expected unchanged active r028 connection'}
 $result.oldPlugin=$entries[0].package;$result.configHash=(Get-FileHash -LiteralPath $config).Hash
 $result.processes=@(foreach($port in @(5220,5223,6308)){
  $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen)
  if($listeners.Count -ne 1){throw 'Unexpected listener'}
  $p=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listeners[0].OwningProcess)
  @{port=$port;pid=$p.ProcessId;path=$p.ExecutablePath;startUtc=$p.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $p.ExecutablePath).Hash}
 })
 $native=@($result.processes|Where-Object {$_.port -eq 6308})[0]
 Phase currentSources {node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $result.oldPlugin}
 $inventory=Get-Content (Join-Path $output 'currentSources.log') -Raw|ConvertFrom-Json
 if(-not $inventory.allActiveSourcesMatch){throw 'Loaded plugin differs from the approved current connection'}
 $result.loadedSources=@($inventory.projects).Count
 $result.health=(Invoke-RestMethod 'http://127.0.0.1:5220/health').status
 if($result.health -ne 'ok'){throw 'Core health failed'}
 $result.status='prepared-not-installed'
}catch{$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{Pop-Location;$result|ConvertTo-Json -Depth 8|Set-Content (Join-Path $output 'receipt.json');Write-Host "Evidence: $output"}
if($result.status -ne 'prepared-not-installed'){exit 1}
