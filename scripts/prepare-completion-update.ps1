param([Parameter(Mandatory=$true)][string]$Evidence,[Parameter(Mandatory=$true)][string]$PluginName)
$ErrorActionPreference='Stop'
if(-not $env:BOY_SCOUT_VERIFY_SESSION){throw 'Use invoke-verify.ps1'}
$root=Split-Path -Parent $PSScriptRoot
$Evidence=(Resolve-Path -LiteralPath $Evidence).Path
if(-not $Evidence.StartsWith((Join-Path $root 'artifacts/completion-controls')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Only task verification evidence accepted'}
$proof=Get-Content (Join-Path $Evidence 'receipt.json') -Raw|ConvertFrom-Json
if($proof.status -ne 'passed-not-installed' -or @($proof.phases|Where-Object {$_.exit -ne 0}).Count -or -not @($proof.phases|Where-Object {$_.name -eq 'build'}).Count){throw 'Full successful build/Chrome proof required'}
$output=Join-Path $root ('artifacts/completion-controls-candidate/'+[guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($output)
$result=[ordered]@{status='preparing';installed=$false;workingChanges=$false;modelCalls=0;realTelegramCalls=0;evidence=$Evidence;preserved=@();phases=@()}
function Copy-Checked([string]$Source,[string]$Destination){
 $hash=(Get-FileHash -LiteralPath $Source).Hash
 [void][IO.Directory]::CreateDirectory((Split-Path -Parent $Destination))
 [IO.File]::Copy($Source,$Destination,$false)
 if((Get-FileHash -LiteralPath $Source).Hash -cne $hash -or (Get-FileHash -LiteralPath $Destination).Hash -cne $hash){throw 'Candidate copy changed'}
 $result.preserved+=@{path=$Destination;sha256=$hash}
}
function Phase([string]$Name,[scriptblock]$Action){
 & $Action *> (Join-Path $output ($Name+'.log'))
 $code=$LASTEXITCODE;$result.phases+=@{name=$Name;exit=$code};Write-Host "$Name exit=$code"
 if($code -ne 0){throw "$Name failed"}
}
Push-Location $root
try{
 foreach($leaf in @('ainbox.exe','ainbox.pdb')){Copy-Checked (Join-Path $root ('artifacts/choices-target/debug/'+$leaf)) (Join-Path $output ('core/'+$leaf))}
 $assets=Join-Path $root 'web/dist/completion-controls-verify/browser'
 foreach($file in Get-ChildItem -LiteralPath $assets -File -Recurse){Copy-Checked $file.FullName (Join-Path $output ('ui/'+[IO.Path]::GetRelativePath($assets,$file.FullName)))}
 Phase stagePlugin {& ./scripts/stage-opencode-plugin.ps1 -Name $PluginName}
 $result.plugin=Join-Path $root ('artifacts/opencode-staging/'+$PluginName)
 Phase stagedLoader {& ./scripts/verify-opencode-plugin.ps1 -StagedName $PluginName}
 $result.pluginHashes=@(Get-ChildItem -LiteralPath $result.plugin -File -Recurse|ForEach-Object {@{path=[IO.Path]::GetRelativePath($result.plugin,$_.FullName);sha256=(Get-FileHash -LiteralPath $_.FullName).Hash}})
 $config=Join-Path $env:USERPROFILE '.config/opencode/opencode.jsonc'
 $settings=[IO.File]::ReadAllText($config)|ConvertFrom-Json
 $entries=@($settings.plugins|Where-Object {$_.package -match 'opencode-staging/r026-question-runtime-20261223$'})
 if($entries.Count -ne 1 -or $entries[0].options.enabled -ne $true -or $entries[0].options.coreBaseUrl -cne 'http://127.0.0.1:5220/'){throw 'Expected unchanged active r026 global configuration'}
 $result.configHash=(Get-FileHash -LiteralPath $config).Hash;$result.oldPlugin=[string]$entries[0].package
 $result.processes=@(foreach($port in @(5220,5223,[int]$entries[0].options.providerPort)){
  $listeners=@(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen)
  if($listeners.Count -ne 1){throw 'Unexpected listener ownership'}
  $process=Get-CimInstance Win32_Process -Filter ('ProcessId='+$listeners[0].OwningProcess)
  @{port=$port;pid=$process.ProcessId;path=$process.ExecutablePath;startUtc=$process.CreationDate.ToUniversalTime().ToString('o');sha256=(Get-FileHash -LiteralPath $process.ExecutablePath).Hash}
 })
 $result.openCodeProcessCandidates=@(Get-CimInstance Win32_Process -Filter "Name='opencode.exe'"|ForEach-Object {@{pid=$_.ProcessId;path=$_.ExecutablePath}})
 $native=@($result.processes|Where-Object {$_.port -eq [int]$entries[0].options.providerPort})[0]
 Phase existingNativePreview {node integrations/opencode/scripts/preview-completion-update.mjs $native.pid $result.oldPlugin}
 $result.native=Get-Content (Join-Path $output 'existingNativePreview.log') -Raw|ConvertFrom-Json
 if(-not $result.native.allActiveSourcesMatch){throw 'A loaded source differs from the old package; obtain a scoped plan before deployment'}
 $result.health=(Invoke-RestMethod 'http://127.0.0.1:5220/health').status
 $result.accountRegistered=(Invoke-RestMethod 'http://127.0.0.1:5220/admin/auth/status').registered
 if($result.health -ne 'ok' -or $result.accountRegistered -ne $true){throw 'Existing healthy account required'}
 $result.plan=@('WAL-aware DB backup and previous exe/UI/config backup after separate approval','Switch only AInbox plugin package through global config watcher; verify every already-loaded source and plugin-owned default before removing core API','After separate lifecycle approval restart only AInbox core with frozen core/UI; keep adapter/OpenCode running','Re-login owner UI; verify preserved account/data/grants/pairing and all affected visible clients; do not silently reload unresolved sessions')
 $result.coreRestartRequired=$true;$result.adapterRestartRequired=$false;$result.openCodeRestartRequired=$false
 $result.clientReloadAuthorized=$false;$result.grantsChanged=$false;$result.autostartChanged=$false
 $result.status='prepared-not-installed'
}catch{$result.status='failed';$result.error=$_.Exception.Message;Write-Warning $_.Exception.Message}
finally{$result|ConvertTo-Json -Depth 10|Set-Content (Join-Path $output 'receipt.json');Pop-Location;Write-Host "Prepared evidence: $output"}
if($result.status -ne 'prepared-not-installed'){exit 1}
